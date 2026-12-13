//! HTTP calls to an OpenAI-compatible API: `GET {base}/models` and a streamed
//! `POST {base}/chat/completions`, with every failure turned into a message
//! that says what happened and what to do.

use super::protocol::{self, AiEvent, AiModel, AiReply, ChatRequest};
use super::settings::{self, ApiKey};
use super::stream::{Flow, ReplyBuilder, SseDecoder};
use crate::error::AppError;
use futures_util::StreamExt;
use reqwest::header::CONTENT_TYPE;
use reqwest::{RequestBuilder, Response, StatusCode, Url};
use serde_json::Value;
use std::time::Duration;

/// A model list comes back in seconds: "Test connection" shouldn't wait out the idle limit.
const MODELS_TIMEOUT: Duration = Duration::from_secs(30);
/// Most of an error answer read for its message.
const ERROR_BODY_LIMIT: usize = 16 * 1024;

/// Network limits.
#[derive(Debug, Clone)]
pub struct ClientOptions {
    /// Giving up on an address that doesn't accept the connection.
    pub connect_timeout: Duration,
    /// Giving up when the service sends nothing for this long: before its answer
    /// starts (queueing, reading the prompt) or between two pieces of it.
    /// Answers stream for minutes, so there is no limit on the whole request.
    pub idle_timeout: Duration,
    /// Honour `HTTP(S)_PROXY`. Tests turn it off, so they only ever reach 127.0.0.1.
    pub env_proxy: bool,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(180),
            env_proxy: true,
        }
    }
}

/// Where requests go: the API root and the key sent with them.
#[derive(Debug)]
pub struct Endpoint {
    root: Url,
    key: Option<ApiKey>,
}

impl Endpoint {
    /// Fails unless `base_url` is an `http`/`https` address (see [`settings::api_root`]).
    pub fn new(base_url: &str, key: Option<ApiKey>) -> Result<Self, AppError> {
        Ok(Self {
            root: settings::api_root(base_url)?,
            key,
        })
    }

    /// `path` (such as `chat/completions`) under the API root, keeping any query string.
    fn url(&self, path: &str) -> Url {
        let mut url = self.root.clone();
        // Only URLs that can't be a base (`mailto:`) refuse; the root is http(s).
        if let Ok(mut segments) = url.path_segments_mut() {
            segments.pop_if_empty().extend(path.split('/'));
        }
        url
    }

    /// `host:port` for messages, the port only when the address names one.
    fn host(&self) -> String {
        let host = self.root.host_str().unwrap_or_default();
        match self.root.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        }
    }
}

/// The HTTP client. One per app: it keeps connections to the service open between requests.
#[derive(Debug, Clone)]
pub struct AiClient {
    http: reqwest::Client,
}

impl AiClient {
    pub fn new(options: &ClientOptions) -> Result<Self, reqwest::Error> {
        let mut builder = reqwest::Client::builder()
            .user_agent(concat!("Tantou/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(options.connect_timeout)
            .read_timeout(options.idle_timeout);
        if !options.env_proxy {
            builder = builder.no_proxy();
        }
        Ok(Self {
            http: builder.build()?,
        })
    }

    /// The models the service offers, sorted by id.
    pub async fn list_models(&self, endpoint: &Endpoint) -> Result<Vec<AiModel>, AppError> {
        let request = self
            .http
            .get(endpoint.url("models"))
            .timeout(MODELS_TIMEOUT);
        let response = send(endpoint, request).await?;
        let body = response.bytes().await.map_err(|err| transfer_error(&err))?;
        protocol::parse_models(&body)
    }

    /// Sends `body` and reads the answer, streamed or not, reporting progress to `emit`.
    pub async fn chat(
        &self,
        endpoint: &Endpoint,
        body: &ChatRequest<'_>,
        mut emit: impl FnMut(AiEvent) + Send,
    ) -> Result<AiReply, AppError> {
        let request = self.http.post(endpoint.url("chat/completions")).json(body);
        let response = send(endpoint, request).await?;
        if is_json(&response) {
            read_completion(response, &mut emit).await
        } else {
            read_stream(response, &mut emit).await
        }
    }
}

/// Sends `request` with the key, if there is one; a failure or an error status
/// becomes a message for the user.
async fn send(endpoint: &Endpoint, request: RequestBuilder) -> Result<Response, AppError> {
    let request = match &endpoint.key {
        Some(key) => request.bearer_auth(key.expose()),
        None => request,
    };
    let response = request
        .send()
        .await
        .map_err(|err| request_error(endpoint, &err))?;
    if response.status().is_success() {
        Ok(response)
    } else {
        Err(status_error(endpoint, response).await)
    }
}

/// The service ignored `stream` and sent one JSON document.
fn is_json(response: &Response) -> bool {
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let essence = content_type.split(';').next().unwrap_or_default().trim();
    essence.eq_ignore_ascii_case("application/json") || essence.ends_with("+json")
}

async fn read_stream<F>(response: Response, emit: &mut F) -> Result<AiReply, AppError>
where
    F: FnMut(AiEvent) + Send,
{
    let mut decoder = SseDecoder::default();
    let mut reply = ReplyBuilder::default();
    let mut body = std::pin::pin!(response.bytes_stream());
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(|err| transfer_error(&err))?;
        if reply.push_events(decoder.push(&chunk), emit)? == Flow::Done {
            return reply.finish();
        }
    }
    reply.push_events(decoder.finish(), emit)?;
    reply.finish()
}

async fn read_completion<F>(response: Response, emit: &mut F) -> Result<AiReply, AppError>
where
    F: FnMut(AiEvent) + Send,
{
    let body = response.bytes().await.map_err(|err| transfer_error(&err))?;
    let mut reply = ReplyBuilder::default();
    if let Ok(completion) = serde_json::from_slice::<Value>(&body) {
        reply.push_completion(&completion, emit)?;
    }
    reply.finish()
}

/// The request never got an answer.
fn request_error(endpoint: &Endpoint, err: &reqwest::Error) -> AppError {
    AppError::Ai(if err.is_connect() {
        format!(
            "Couldn't reach the AI service at {}. Check the address and your network.",
            endpoint.host()
        )
    } else if err.is_timeout() {
        "The AI service didn't answer in time. It may be busy; try again.".into()
    } else if err.is_builder() {
        "The API key or the address has characters that can't be sent. Check them in Settings."
            .into()
    } else {
        format!(
            "Couldn't talk to the AI service at {}: {}",
            endpoint.host(),
            root_cause(err)
        )
    })
}

/// The answer started but broke off.
fn transfer_error(err: &reqwest::Error) -> AppError {
    AppError::Ai(if err.is_timeout() {
        "The AI service stopped responding.".into()
    } else {
        "The connection to the AI service was lost while it was answering.".into()
    })
}

async fn status_error(endpoint: &Endpoint, response: Response) -> AppError {
    let status = response.status();
    if status == StatusCode::UNAUTHORIZED {
        return AppError::Ai(if endpoint.key.is_some() {
            "The AI service refused the API key. Check it in Settings.".into()
        } else {
            "The AI service needs an API key. Add it in Settings.".into()
        });
    }
    // A proxy's HTML error page says nothing the status doesn't.
    let html = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.to_ascii_lowercase().contains("html"));
    let body = read_prefix(response, ERROR_BODY_LIMIT).await;
    let detail = if html {
        None
    } else {
        protocol::body_message(&body)
    };
    AppError::Ai(match detail {
        Some(detail) => format!("The AI service answered {}: {detail}", status.as_u16()),
        None => format!("The AI service answered {status}."),
    })
}

/// Up to `limit` bytes of the body; a body that breaks off yields what arrived.
async fn read_prefix(mut response: Response, limit: usize) -> Vec<u8> {
    let mut body = Vec::new();
    while body.len() < limit {
        match response.chunk().await {
            Ok(Some(chunk)) => body.extend_from_slice(&chunk),
            Ok(None) | Err(_) => break,
        }
    }
    body
}

/// The innermost error's text: "connection reset" rather than "error sending request for url (...)".
fn root_cause(err: &(dyn std::error::Error + 'static)) -> String {
    let mut cause = err;
    while let Some(next) = cause.source() {
        cause = next;
    }
    cause.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(base_url: &str) -> Endpoint {
        Endpoint::new(base_url, None).expect("valid address")
    }

    #[test]
    fn url_should_put_the_path_under_v1_for_a_bare_host() {
        assert_eq!(
            endpoint("http://localhost:8080")
                .url("chat/completions")
                .as_str(),
            "http://localhost:8080/v1/chat/completions"
        );
    }

    #[test]
    fn url_should_put_the_path_under_a_given_path() {
        assert_eq!(
            endpoint("https://generativelanguage.googleapis.com/v1beta/openai/")
                .url("models")
                .as_str(),
            "https://generativelanguage.googleapis.com/v1beta/openai/models"
        );
    }

    #[test]
    fn url_should_keep_a_query_string() {
        assert_eq!(
            endpoint("https://example.com/openai?api-version=1")
                .url("models")
                .as_str(),
            "https://example.com/openai/models?api-version=1"
        );
    }

    #[test]
    fn host_should_include_an_explicit_port() {
        assert_eq!(endpoint("http://localhost:8080").host(), "localhost:8080");
    }

    #[test]
    fn host_should_be_bare_for_a_default_port() {
        assert_eq!(
            endpoint("https://api.openai.com/v1").host(),
            "api.openai.com"
        );
    }

    #[test]
    fn endpoint_debug_output_should_not_reveal_the_key() {
        let endpoint = Endpoint::new("http://localhost", ApiKey::new("sk-secret")).expect("valid");
        assert!(!format!("{endpoint:?}").contains("sk-secret"));
    }
}
