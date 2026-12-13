//! End-to-end tests of the AI commands' logic (everything below the Tauri
//! IPC layer) against one-request mock servers on 127.0.0.1. They never reach
//! a real AI service: proxies from the environment are off as well.

use super::client::ClientOptions;
use super::protocol::{AiEvent, AiModel, AiReply, AiSettingsView, ChatMessage, ToolCall, ToolDef};
use super::settings::{AiSettings, MemoryStore};
use super::{AiState, STOPPED};
use crate::error::AppError;
use serde_json::{Value, json};
use std::future::Future;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

/// Longest any test waits for an answer before failing.
const PATIENCE: Duration = Duration::from_secs(15);

/// A request as the mock server received it.
#[derive(Debug, Default)]
struct Seen {
    head: String,
    body: Vec<u8>,
}

impl Seen {
    fn request_line(&self) -> &str {
        self.head.lines().next().unwrap_or_default()
    }

    fn header(&self, name: &str) -> Option<&str> {
        header_value(&self.head, name)
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_default()
    }
}

/// A header's value in a request head (the request line is skipped).
fn header_value<'h>(head: &'h str, name: &str) -> Option<&'h str> {
    head.lines().skip(1).find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

/// What the mock server does after reading the request.
struct Script {
    /// Raw HTTP response pieces, each written and flushed separately.
    pieces: Vec<Vec<u8>>,
    /// After the last piece, keep the connection open and silent.
    stall: bool,
}

/// A server on 127.0.0.1 that answers one request with a [`Script`].
struct MockServer {
    base_url: String,
    seen: JoinHandle<Seen>,
}

impl MockServer {
    async fn start(script: Script) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind 127.0.0.1");
        let base_url = format!("http://{}", listener.local_addr().expect("local address"));
        let seen = tokio::spawn(async move {
            let Ok((mut socket, _)) = listener.accept().await else {
                return Seen::default();
            };
            let _ = socket.set_nodelay(true);
            let seen = read_request(&mut socket).await;
            for piece in script.pieces {
                if socket.write_all(&piece).await.is_err() {
                    return seen;
                }
                let _ = socket.flush().await;
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            if script.stall {
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
            let _ = socket.shutdown().await;
            seen
        });
        Self { base_url, seen }
    }

    /// The request it received (waits for the server to finish).
    async fn seen(self) -> Seen {
        within(self.seen).await.unwrap_or_default()
    }
}

async fn read_request(socket: &mut TcpStream) -> Seen {
    let mut data = Vec::new();
    let mut buffer = [0u8; 4096];
    let head_end = loop {
        if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break end;
        }
        match socket.read(&mut buffer).await {
            Ok(0) | Err(_) => return Seen::default(),
            Ok(n) => data.extend_from_slice(&buffer[..n]),
        }
    };
    let head = String::from_utf8_lossy(&data[..head_end]).into_owned();
    let body_start = head_end + 4;
    let length = header_value(&head, "content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    while data.len() < body_start + length {
        match socket.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(n) => data.extend_from_slice(&buffer[..n]),
        }
    }
    Seen {
        head,
        body: data.get(body_start..).unwrap_or_default().to_vec(),
    }
}

fn head(status: &str, content_type: &str) -> Vec<u8> {
    format!("HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nConnection: close\r\n\r\n")
        .into_bytes()
}

/// A complete answer with a known length.
fn answer(status: &str, content_type: &str, body: &str) -> Script {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    Script {
        pieces: vec![response.into_bytes()],
        stall: false,
    }
}

/// An event stream whose body arrives in `piece_size`-byte pieces (splitting
/// JSON and UTF-8 characters), then ends.
fn event_stream(body: &str, piece_size: usize) -> Script {
    let mut pieces = vec![head("200 OK", "text/event-stream")];
    pieces.extend(body.as_bytes().chunks(piece_size).map(<[u8]>::to_vec));
    Script {
        pieces,
        stall: false,
    }
}

/// Starts an event stream with `body`, then goes silent without closing.
fn stalled_stream(body: &str) -> Script {
    Script {
        pieces: vec![
            head("200 OK", "text/event-stream"),
            body.as_bytes().to_vec(),
        ],
        stall: true,
    }
}

fn sse(chunks: &[Value]) -> String {
    chunks.iter().map(|c| format!("data: {c}\n\n")).collect()
}

fn delta(delta: Value) -> Value {
    json!({"object": "chat.completion.chunk", "choices": [{"index": 0, "delta": delta, "finish_reason": null}]})
}

/// A thinking model's streamed answer: reasoning, text, then two tool calls in pieces.
fn streamed_answer() -> String {
    let mut body = sse(&[
        delta(json!({"role": "assistant", "content": null})),
        delta(json!({"reasoning_content": "Plan"})),
        delta(json!({"content": "Añadiré "})),
        delta(json!({"content": "el texto."})),
        delta(
            json!({"tool_calls": [{"index": 0, "id": "call_x", "type": "function", "function": {"name": "add_text", "arguments": ""}}]}),
        ),
        delta(json!({"tool_calls": [{"index": 0, "function": {"arguments": "{\"page\":1,"}}]})),
        delta(
            json!({"tool_calls": [{"index": 0, "function": {"arguments": "\"text\":\"Hola\"}"}}]}),
        ),
        delta(
            json!({"tool_calls": [{"index": 1, "function": {"name": "rotate_page", "arguments": "{\"page\":2}"}}]}),
        ),
        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]}),
    ]);
    body.insert_str(0, ": keep-alive\n\n");
    body.push_str("data: [DONE]\n\n");
    body
}

fn call(id: &str, name: &str, arguments: &str) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: name.into(),
        arguments: arguments.into(),
    }
}

fn user(text: &str) -> Vec<ChatMessage> {
    vec![ChatMessage {
        role: "user".into(),
        content: Some(text.into()),
        tool_calls: None,
        tool_call_id: None,
    }]
}

fn tool(name: &str) -> ToolDef {
    ToolDef {
        name: name.into(),
        description: "A test tool".into(),
        parameters: json!({"type": "object", "properties": {}}),
    }
}

/// Awaits `future`, failing the test if it takes longer than [`PATIENCE`].
async fn within<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(PATIENCE, future)
        .await
        .expect("finished in time")
}

fn message<T>(result: Result<T, AppError>) -> Option<String> {
    result.err().map(|err| err.to_string())
}

/// An `AiState` with its settings in a temporary folder and the key in memory.
struct TestApp {
    state: AiState,
    dir: tempfile::TempDir,
}

impl TestApp {
    fn new(key: Option<&str>) -> Self {
        Self::with_idle_timeout(key, Duration::from_secs(20))
    }

    fn with_idle_timeout(key: Option<&str>, idle_timeout: Duration) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let options = ClientOptions {
            connect_timeout: Duration::from_secs(5),
            idle_timeout,
            env_proxy: false,
        };
        let state = AiState::with_parts(dir.path(), Box::new(MemoryStore::with_key(key)), &options);
        Self { state, dir }
    }

    /// Saves `base_url` as the service address, keeping the stored key.
    fn use_address(&self, base_url: &str) {
        self.state
            .save_settings(base_url, "test-model", None)
            .expect("save settings");
    }

    /// Runs `ai_chat`'s logic against the saved address, collecting its events.
    async fn chat(
        &self,
        request_id: &str,
        messages: &[ChatMessage],
        tools: &[ToolDef],
    ) -> (Result<AiReply, AppError>, Vec<AiEvent>) {
        let mut events = Vec::new();
        let result = within(
            self.state
                .chat(request_id, messages, tools, |event| events.push(event)),
        )
        .await;
        (result, events)
    }

    fn view(&self) -> Option<AiSettingsView> {
        self.state.settings_view().ok()
    }
}

/// Runs one chat against a server following `script`; returns the result and what the server saw.
async fn chat_with(
    script: Script,
    key: Option<&str>,
    tools: &[ToolDef],
) -> (Result<AiReply, AppError>, Vec<AiEvent>, Seen) {
    let server = MockServer::start(script).await;
    let app = TestApp::new(key);
    app.use_address(&server.base_url);
    let (result, events) = app.chat("r1", &user("Hola"), tools).await;
    (result, events, server.seen().await)
}

fn expected_streamed_reply() -> AiReply {
    AiReply {
        content: "Añadiré el texto.".into(),
        tool_calls: vec![
            call("call_x", "add_text", "{\"page\":1,\"text\":\"Hola\"}"),
            call("call_1", "rotate_page", "{\"page\":2}"),
        ],
        finish_reason: Some("tool_calls".into()),
    }
}

#[tokio::test]
async fn chat_should_send_the_stored_key_as_a_bearer_token() {
    let (_, _, seen) =
        chat_with(event_stream(&streamed_answer(), 64), Some(" sk-test "), &[]).await;
    assert_eq!(seen.header("authorization"), Some("Bearer sk-test"));
}

#[tokio::test]
async fn chat_should_send_no_authorization_without_a_key() {
    let (_, _, seen) = chat_with(event_stream(&streamed_answer(), 64), None, &[]).await;
    assert_eq!(seen.header("authorization"), None);
}

#[tokio::test]
async fn chat_should_post_to_v1_chat_completions_for_a_bare_host() {
    let (_, _, seen) = chat_with(event_stream(&streamed_answer(), 64), None, &[]).await;
    assert_eq!(seen.request_line(), "POST /v1/chat/completions HTTP/1.1");
}

#[tokio::test]
async fn chat_should_send_model_stream_and_tools() {
    let (_, _, seen) = chat_with(
        event_stream(&streamed_answer(), 64),
        None,
        &[tool("add_text")],
    )
    .await;
    let body = seen.json();
    assert_eq!(
        (
            &body["model"],
            &body["stream"],
            &body["tools"][0]["type"],
            &body["tools"][0]["function"]["name"],
            &body["messages"][0],
        ),
        (
            &json!("test-model"),
            &json!(true),
            &json!("function"),
            &json!("add_text"),
            &json!({"role": "user", "content": "Hola"}),
        )
    );
}

#[tokio::test]
async fn chat_should_leave_out_tools_when_there_are_none() {
    let (_, _, seen) = chat_with(event_stream(&streamed_answer(), 64), None, &[]).await;
    assert!(seen.json().get("tools").is_none());
}

#[tokio::test]
async fn chat_should_assemble_a_streamed_answer_from_small_pieces() {
    let (result, _, _) = chat_with(event_stream(&streamed_answer(), 7), None, &[]).await;
    assert_eq!(result.ok(), Some(expected_streamed_reply()));
}

#[tokio::test]
async fn chat_should_report_streamed_progress_in_order() {
    let (_, events, _) = chat_with(event_stream(&streamed_answer(), 7), None, &[]).await;
    assert_eq!(
        events,
        vec![
            AiEvent::Reasoning {
                delta: "Plan".into()
            },
            AiEvent::Text {
                delta: "Añadiré ".into()
            },
            AiEvent::Text {
                delta: "el texto.".into()
            },
            AiEvent::ToolCall {
                name: "add_text".into()
            },
            AiEvent::ToolCall {
                name: "rotate_page".into()
            },
        ]
    );
}

#[tokio::test]
async fn chat_should_read_a_json_answer_when_the_server_ignores_stream() {
    let completion = json!({
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "finish_reason": "tool_calls",
            "message": {
                "role": "assistant",
                "content": "Rotating it.",
                "tool_calls": [{"id": "call_r", "type": "function", "function": {"name": "rotate_page", "arguments": "{\"page\":2}"}}]
            }
        }]
    });
    let script = answer(
        "200 OK",
        "application/json; charset=utf-8",
        &completion.to_string(),
    );
    let (result, events, _) = chat_with(script, None, &[]).await;
    assert_eq!(
        (result.ok(), events.len()),
        (
            Some(AiReply {
                content: "Rotating it.".into(),
                tool_calls: vec![call("call_r", "rotate_page", "{\"page\":2}")],
                finish_reason: Some("tool_calls".into()),
            }),
            2
        )
    );
}

#[tokio::test]
async fn chat_should_say_the_key_was_refused_on_401() {
    let script = answer(
        "401 Unauthorized",
        "application/json",
        r#"{"detail":"clave invalida"}"#,
    );
    let (result, _, _) = chat_with(script, Some("sk-wrong"), &[]).await;
    assert_eq!(
        message(result).as_deref(),
        Some("The AI service refused the API key. Check it in Settings.")
    );
}

#[tokio::test]
async fn chat_should_ask_for_a_key_on_401_without_one() {
    let script = answer(
        "401 Unauthorized",
        "application/json",
        r#"{"detail":"falta la clave"}"#,
    );
    let (result, _, _) = chat_with(script, None, &[]).await;
    assert_eq!(
        message(result).as_deref(),
        Some("The AI service needs an API key. Add it in Settings.")
    );
}

#[tokio::test]
async fn chat_should_quote_the_server_on_other_statuses() {
    let script = answer(
        "404 Not Found",
        "application/json",
        r#"{"detail":"modelo desconocido: test-model"}"#,
    );
    let (result, _, _) = chat_with(script, None, &[]).await;
    assert_eq!(
        message(result).as_deref(),
        Some("The AI service answered 404: modelo desconocido: test-model")
    );
}

#[tokio::test]
async fn chat_should_not_quote_an_html_error_page() {
    let script = answer(
        "502 Bad Gateway",
        "text/html",
        "<html><head><title>502 Bad Gateway</title></head><body>nginx</body></html>",
    );
    let (result, _, _) = chat_with(script, None, &[]).await;
    assert_eq!(
        message(result).as_deref(),
        Some("The AI service answered 502 Bad Gateway.")
    );
}

#[tokio::test]
async fn chat_should_report_an_error_sent_mid_stream() {
    let body = sse(&[
        delta(json!({"content": "Empiezo"})),
        json!({"error": {"type": "timeout", "message": "se agoto el limite de 300 s generando la respuesta"}}),
    ]);
    let (result, _, _) = chat_with(event_stream(&body, 64), None, &[]).await;
    assert_eq!(
        message(result).as_deref(),
        Some(
            "The AI service reported an error: se agoto el limite de 300 s generando la respuesta"
        )
    );
}

#[tokio::test]
async fn chat_should_return_promptly_when_stopped_mid_stream() {
    let server = MockServer::start(stalled_stream(&sse(&[delta(json!({"content": "Hel"}))]))).await;
    let app = TestApp::new(None);
    app.use_address(&server.base_url);
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let messages = user("Hola");
    let chat = app.state.chat("stop-me", &messages, &[], move |event| {
        let _ = sender.send(event);
    });
    let stop = async {
        receiver.recv().await;
        app.state.cancel("stop-me");
        Instant::now()
    };
    let (result, stopped_at) = within(async { tokio::join!(chat, stop) }).await;
    let reaction = stopped_at.elapsed();
    assert_eq!(
        (
            message(result).as_deref(),
            reaction < Duration::from_secs(2)
        ),
        (Some(STOPPED), true)
    );
}

#[tokio::test]
async fn chat_should_stop_at_once_when_cancelled_before_it_started() {
    let server = MockServer::start(event_stream(&streamed_answer(), 64)).await;
    let app = TestApp::new(None);
    app.use_address(&server.base_url);
    app.state.cancel("early");
    let (result, _) = app.chat("early", &user("Hola"), &[]).await;
    assert_eq!(message(result).as_deref(), Some(STOPPED));
}

#[tokio::test]
async fn chat_should_fail_when_the_service_goes_silent() {
    let server = MockServer::start(stalled_stream(&sse(&[delta(json!({"content": "Hel"}))]))).await;
    let app = TestApp::with_idle_timeout(None, Duration::from_millis(400));
    app.use_address(&server.base_url);
    let (result, _) = app.chat("silent", &user("Hola"), &[]).await;
    assert_eq!(
        message(result).as_deref(),
        Some("The AI service stopped responding.")
    );
}

#[tokio::test]
async fn chat_should_say_when_the_service_cannot_be_reached() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    drop(listener);
    let app = TestApp::new(None);
    app.use_address(&format!("http://{address}"));
    let (result, _) = app.chat("unreachable", &user("Hola"), &[]).await;
    assert_eq!(
        message(result),
        Some(format!(
            "Couldn't reach the AI service at {address}. Check the address and your network."
        ))
    );
}

const MODELS: &str = r#"{"object":"list","data":[
    {"id":"qwen4-35b-a3b","object":"model","owned_by":"gateway","context_length":131072},
    {"id":"gemma-4-12b","object":"model","owned_by":"gateway"}
]}"#;

/// Runs `ai_list_models`' logic against a server answering [`MODELS`].
async fn list_models_with(
    stored_key: Option<&str>,
    given_key: Option<&str>,
) -> (Result<Vec<AiModel>, AppError>, Seen) {
    let server = MockServer::start(answer("200 OK", "application/json", MODELS)).await;
    let app = TestApp::new(stored_key);
    let result = within(app.state.list_models(&server.base_url, given_key)).await;
    (result, server.seen().await)
}

#[tokio::test]
async fn list_models_should_sort_by_id_and_read_context_length() {
    let (result, _) = list_models_with(None, None).await;
    assert_eq!(
        result.ok(),
        Some(vec![
            AiModel {
                id: "gemma-4-12b".into(),
                context_length: None
            },
            AiModel {
                id: "qwen4-35b-a3b".into(),
                context_length: Some(131_072)
            },
        ])
    );
}

#[tokio::test]
async fn list_models_should_get_v1_models_for_a_bare_host() {
    let (_, seen) = list_models_with(None, None).await;
    assert_eq!(seen.request_line(), "GET /v1/models HTTP/1.1");
}

#[tokio::test]
async fn list_models_should_use_the_stored_key_when_given_none() {
    let (_, seen) = list_models_with(Some("sk-stored"), None).await;
    assert_eq!(seen.header("authorization"), Some("Bearer sk-stored"));
}

#[tokio::test]
async fn list_models_should_send_no_key_when_given_an_empty_one() {
    let (_, seen) = list_models_with(Some("sk-stored"), Some("")).await;
    assert_eq!(seen.header("authorization"), None);
}

#[tokio::test]
async fn list_models_should_send_a_given_key_instead_of_the_stored_one() {
    let (_, seen) = list_models_with(Some("sk-stored"), Some(" sk-typed ")).await;
    assert_eq!(seen.header("authorization"), Some("Bearer sk-typed"));
}

#[tokio::test]
async fn list_models_should_reject_an_address_without_a_scheme() {
    let app = TestApp::new(None);
    let result = within(app.state.list_models("127.0.0.1:9", None)).await;
    assert!(matches!(result, Err(AppError::Ai(_))));
}

#[test]
fn get_settings_should_report_the_defaults_and_no_key() {
    let app = TestApp::new(None);
    let defaults = AiSettings::default();
    assert_eq!(
        app.view(),
        Some(AiSettingsView {
            base_url: defaults.base_url,
            model: defaults.model,
            has_key: false,
        })
    );
}

#[test]
fn save_settings_should_tidy_the_address_and_model() {
    let app = TestApp::new(None);
    let saved = app
        .state
        .save_settings(" http://localhost:8080/ ", " gemma ", None)
        .ok();
    assert_eq!(
        saved,
        Some(AiSettingsView {
            base_url: "http://localhost:8080".into(),
            model: "gemma".into(),
            has_key: false,
        })
    );
}

#[test]
fn save_settings_should_keep_the_key_when_none_is_given() {
    let app = TestApp::new(Some("sk-old"));
    let saved = app.state.save_settings("http://localhost:8080", "m", None);
    assert_eq!(saved.map(|view| view.has_key).ok(), Some(true));
}

#[test]
fn save_settings_should_delete_the_key_when_given_an_empty_one() {
    let app = TestApp::new(Some("sk-old"));
    let saved = app
        .state
        .save_settings("http://localhost:8080", "m", Some(""));
    assert_eq!(saved.map(|view| view.has_key).ok(), Some(false));
}

#[test]
fn save_settings_should_store_a_new_key_trimmed() {
    let app = TestApp::new(Some("sk-old"));
    app.state
        .save_settings("http://localhost:8080", "m", Some("  sk-new \n"))
        .expect("save");
    let stored = app.state.secrets.get().ok().flatten();
    assert_eq!(stored.as_ref().map(|key| key.expose()), Some("sk-new"));
}

#[test]
fn save_settings_should_reject_a_bad_address_and_change_nothing() {
    let app = TestApp::new(Some("sk-old"));
    let before = app.view();
    let result = app.state.save_settings("ftp://files", "m", Some(""));
    assert_eq!((result.is_err(), app.view()), (true, before));
}

#[test]
fn saved_settings_should_survive_a_restart() {
    let app = TestApp::new(None);
    app.state
        .save_settings("https://api.openai.com/v1", "gpt-test", None)
        .expect("save");
    let restarted = AiState::with_parts(
        app.dir.path(),
        Box::new(MemoryStore::default()),
        &ClientOptions::default(),
    );
    assert_eq!(
        restarted
            .settings_view()
            .ok()
            .map(|view| (view.base_url, view.model)),
        Some((
            "https://api.openai.com/v1".to_owned(),
            "gpt-test".to_owned()
        ))
    );
}
