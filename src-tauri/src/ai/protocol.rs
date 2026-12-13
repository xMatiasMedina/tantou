//! The IPC contract with the front end, and the OpenAI wire format it maps to.
//!
//! IPC types use camelCase, like every Tantou command; requests and answers
//! of the AI service use OpenAI's snake_case shapes. Answers are read
//! leniently: a field of an unexpected type is skipped, not fatal, because
//! "OpenAI-compatible" servers differ in the details.

use crate::error::AppError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Longest server message shown to the user, in characters.
const MAX_MESSAGE_CHARS: usize = 300;

/// The saved settings as the front end sees them: whether a key is stored, never the key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiSettingsView {
    pub base_url: String,
    pub model: String,
    pub has_key: bool,
}

/// One model the service offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiModel {
    pub id: String,
    /// Context window in tokens, when the service publishes it.
    pub context_length: Option<u32>,
}

/// One message of the conversation, as the front end keeps it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    /// `system`, `user`, `assistant` or `tool`.
    pub role: String,
    pub content: Option<String>,
    /// The tools an assistant message asked for.
    pub tool_calls: Option<Vec<ToolCall>>,
    /// On a `tool` message: the call this is the result of.
    pub tool_call_id: Option<String>,
}

/// A tool the model asked to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// JSON text exactly as the model wrote it (it may not even be valid JSON).
    pub arguments: String,
}

/// A tool the model may call; `parameters` is its JSON Schema.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

/// Progress of an answer, sent to the front end while it streams.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AiEvent {
    /// More answer text.
    Text { delta: String },
    /// More of a thinking model's reasoning; not part of the answer.
    Reasoning { delta: String },
    /// The model started a tool call; its arguments are still on the way.
    ToolCall { name: String },
}

/// The finished answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiReply {
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
    /// `stop`, `length`, `tool_calls`... as the service said; `None` if it never did.
    pub finish_reason: Option<String>,
}

/// The `POST /chat/completions` body.
#[derive(Debug, Serialize)]
pub struct ChatRequest<'a> {
    model: &'a str,
    messages: Vec<WireMessage<'a>>,
    stream: bool,
    /// Left out when empty: some servers reject an empty list.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<WireTool<'a>>,
}

impl<'a> ChatRequest<'a> {
    /// A streamed request for `model`.
    pub fn new(model: &'a str, messages: &'a [ChatMessage], tools: &'a [ToolDef]) -> Self {
        Self {
            model,
            messages: messages.iter().map(WireMessage::from).collect(),
            stream: true,
            tools: tools.iter().map(WireTool::from).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
struct WireMessage<'a> {
    role: &'a str,
    /// `null` when absent: OpenAI's form for an assistant turn that only calls tools.
    content: Option<&'a str>,
    /// Left out when empty: OpenAI rejects an empty `tool_calls`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tool_calls: Vec<WireToolCall<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<&'a str>,
}

impl<'a> From<&'a ChatMessage> for WireMessage<'a> {
    fn from(message: &'a ChatMessage) -> Self {
        Self {
            role: &message.role,
            content: message.content.as_deref(),
            tool_calls: message
                .tool_calls
                .iter()
                .flatten()
                .map(WireToolCall::from)
                .collect(),
            tool_call_id: message.tool_call_id.as_deref(),
        }
    }
}

#[derive(Debug, Serialize)]
struct WireToolCall<'a> {
    id: &'a str,
    #[serde(rename = "type")]
    kind: &'static str,
    function: WireFunctionCall<'a>,
}

impl<'a> From<&'a ToolCall> for WireToolCall<'a> {
    fn from(call: &'a ToolCall) -> Self {
        // A call without arguments goes back as `{}`: servers that parse earlier
        // calls' arguments to render their chat template fail on an empty string.
        let arguments = if call.arguments.trim().is_empty() {
            "{}"
        } else {
            &call.arguments
        };
        Self {
            id: &call.id,
            kind: "function",
            function: WireFunctionCall {
                name: &call.name,
                arguments,
            },
        }
    }
}

#[derive(Debug, Serialize)]
struct WireFunctionCall<'a> {
    name: &'a str,
    arguments: &'a str,
}

#[derive(Debug, Serialize)]
struct WireTool<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    function: WireFunction<'a>,
}

impl<'a> From<&'a ToolDef> for WireTool<'a> {
    fn from(tool: &'a ToolDef) -> Self {
        Self {
            kind: "function",
            function: WireFunction {
                name: &tool.name,
                description: &tool.description,
                parameters: &tool.parameters,
            },
        }
    }
}

#[derive(Debug, Serialize)]
struct WireFunction<'a> {
    name: &'a str,
    description: &'a str,
    parameters: &'a Value,
}

/// Reads a `GET /models` answer (`{"data": [{"id": ...}, ...]}`), sorted by id.
pub fn parse_models(body: &[u8]) -> Result<Vec<AiModel>, AppError> {
    let not_a_list = || {
        AppError::Ai(
            "The service at this address didn't answer with a list of models. Check the address."
                .into(),
        )
    };
    let value: Value = serde_json::from_slice(body).map_err(|_| not_a_list())?;
    let entries = value
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(not_a_list)?;
    let mut models: Vec<AiModel> = entries.iter().filter_map(model_entry).collect();
    models.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(models)
}

fn model_entry(entry: &Value) -> Option<AiModel> {
    let id = entry.get("id")?.as_str()?.to_owned();
    // `context_length` is what gateways publish (OpenAI doesn't); vLLM calls it `max_model_len`.
    let context_length = ["context_length", "max_model_len"]
        .iter()
        .find_map(|key| entry.get(key).and_then(Value::as_u64))
        .and_then(|tokens| u32::try_from(tokens).ok());
    Some(AiModel { id, context_length })
}

/// The message in an error document, wherever the server put it:
/// `error.message`, `error` as a string, `detail` (FastAPI) or `message`.
pub fn error_message(value: &Value) -> Option<String> {
    let error = value.get("error");
    let text = error
        .and_then(|e| e.get("message"))
        .and_then(Value::as_str)
        .or_else(|| error.and_then(Value::as_str))
        .or_else(|| value.get("detail").and_then(Value::as_str))
        .or_else(|| value.get("message").and_then(Value::as_str));
    match text {
        Some(text) => tidy(text),
        // FastAPI validation errors put a list of objects in `detail`.
        None => value
            .get("detail")
            .filter(|detail| !detail.is_null())
            .and_then(|detail| tidy(&detail.to_string())),
    }
}

/// The message to show for an error answer: from its JSON when it has one, else its text.
pub fn body_message(body: &[u8]) -> Option<String> {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|value| error_message(&value))
        .or_else(|| tidy(&String::from_utf8_lossy(body)))
}

/// Collapses whitespace and cuts to about 300 characters, so a server's message fits a notice.
pub fn tidy(text: &str) -> Option<String> {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    Some(match collapsed.char_indices().nth(MAX_MESSAGE_CHARS) {
        Some((cut, _)) => format!("{}…", &collapsed[..cut]),
        None => collapsed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn message(role: &str, content: Option<&str>) -> ChatMessage {
        ChatMessage {
            role: role.into(),
            content: content.map(Into::into),
            tool_calls: None,
            tool_call_id: None,
        }
    }

    fn tool_call(id: &str, name: &str, arguments: &str) -> ToolCall {
        ToolCall {
            id: id.into(),
            name: name.into(),
            arguments: arguments.into(),
        }
    }

    fn tool(name: &str) -> ToolDef {
        ToolDef {
            name: name.into(),
            description: format!("Does {name}"),
            parameters: json!({"type": "object", "properties": {}}),
        }
    }

    fn wire(messages: &[ChatMessage], tools: &[ToolDef]) -> Value {
        serde_json::to_value(ChatRequest::new("m", messages, tools)).unwrap_or_default()
    }

    #[test]
    fn chat_request_should_stream_and_name_the_model() {
        let body = wire(&[message("user", Some("hi"))], &[]);
        assert_eq!(
            (&body["model"], &body["stream"]),
            (&json!("m"), &json!(true))
        );
    }

    #[test]
    fn chat_request_should_leave_out_tools_when_there_are_none() {
        let body = wire(&[message("user", Some("hi"))], &[]);
        assert!(body.get("tools").is_none());
    }

    #[test]
    fn chat_request_should_wrap_tools_as_functions() {
        let body = wire(&[message("user", Some("hi"))], &[tool("add_text")]);
        assert_eq!(
            body["tools"],
            json!([{
                "type": "function",
                "function": {
                    "name": "add_text",
                    "description": "Does add_text",
                    "parameters": {"type": "object", "properties": {}}
                }
            }])
        );
    }

    #[test]
    fn chat_request_should_send_assistant_tool_calls_in_openai_form() {
        let mut assistant = message("assistant", None);
        assistant.tool_calls = Some(vec![tool_call("c1", "ping", r#"{"value":7}"#)]);
        let body = wire(&[assistant], &[]);
        assert_eq!(
            body["messages"][0],
            json!({
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "c1",
                    "type": "function",
                    "function": {"name": "ping", "arguments": "{\"value\":7}"}
                }]
            })
        );
    }

    #[test]
    fn chat_request_should_send_tool_results_with_their_call_id() {
        let mut result = message("tool", Some("pong"));
        result.tool_call_id = Some("c1".into());
        let body = wire(&[result], &[]);
        assert_eq!(
            body["messages"][0],
            json!({"role": "tool", "content": "pong", "tool_call_id": "c1"})
        );
    }

    #[test]
    fn chat_request_should_leave_out_an_empty_tool_call_list() {
        let mut assistant = message("assistant", Some("Done."));
        assistant.tool_calls = Some(Vec::new());
        let body = wire(&[assistant], &[]);
        assert!(body["messages"][0].get("tool_calls").is_none());
    }

    #[test]
    fn chat_request_should_send_empty_arguments_as_an_empty_object() {
        let mut assistant = message("assistant", None);
        assistant.tool_calls = Some(vec![tool_call("c1", "list_pages", "")]);
        let body = wire(&[assistant], &[]);
        assert_eq!(
            body["messages"][0]["tool_calls"][0]["function"]["arguments"],
            "{}"
        );
    }

    #[test]
    fn chat_message_should_read_the_front_end_camel_case_form() {
        let parsed: Result<ChatMessage, _> = serde_json::from_value(json!({
            "role": "assistant",
            "content": null,
            "toolCalls": [{"id": "c1", "name": "ping", "arguments": "{}"}],
            "toolCallId": "c0"
        }));
        let expected = ChatMessage {
            role: "assistant".into(),
            content: None,
            tool_calls: Some(vec![tool_call("c1", "ping", "{}")]),
            tool_call_id: Some("c0".into()),
        };
        assert_eq!(parsed.ok(), Some(expected));
    }

    #[test]
    fn chat_message_should_accept_missing_optional_fields() {
        let parsed: Result<ChatMessage, _> =
            serde_json::from_value(json!({"role": "user", "content": "hi"}));
        assert_eq!(parsed.ok(), Some(message("user", Some("hi"))));
    }

    #[test]
    fn events_should_serialize_with_a_camel_case_kind() {
        let events = [
            AiEvent::Text { delta: "a".into() },
            AiEvent::Reasoning { delta: "b".into() },
            AiEvent::ToolCall {
                name: "ping".into(),
            },
        ];
        assert_eq!(
            serde_json::to_value(events).unwrap_or_default(),
            json!([
                {"kind": "text", "delta": "a"},
                {"kind": "reasoning", "delta": "b"},
                {"kind": "toolCall", "name": "ping"}
            ])
        );
    }

    #[test]
    fn reply_should_serialize_in_camel_case_with_a_null_finish_reason() {
        let reply = AiReply {
            content: "hi".into(),
            tool_calls: vec![tool_call("c1", "ping", "{}")],
            finish_reason: None,
        };
        assert_eq!(
            serde_json::to_value(reply).unwrap_or_default(),
            json!({
                "content": "hi",
                "toolCalls": [{"id": "c1", "name": "ping", "arguments": "{}"}],
                "finishReason": null
            })
        );
    }

    #[test]
    fn settings_view_and_model_should_serialize_in_camel_case() {
        let view = AiSettingsView {
            base_url: "http://h".into(),
            model: "m".into(),
            has_key: true,
        };
        let model = AiModel {
            id: "m".into(),
            context_length: None,
        };
        assert_eq!(
            (
                serde_json::to_value(view).unwrap_or_default(),
                serde_json::to_value(model).unwrap_or_default()
            ),
            (
                json!({"baseUrl": "http://h", "model": "m", "hasKey": true}),
                json!({"id": "m", "contextLength": null})
            )
        );
    }

    #[test]
    fn parse_models_should_sort_by_id_and_read_context_length() {
        let body = br#"{"object":"list","data":[
            {"id":"qwen","object":"model","context_length":131072},
            {"id":"gemma","object":"model"}
        ]}"#;
        assert_eq!(
            parse_models(body).ok(),
            Some(vec![
                AiModel {
                    id: "gemma".into(),
                    context_length: None
                },
                AiModel {
                    id: "qwen".into(),
                    context_length: Some(131_072)
                },
            ])
        );
    }

    #[test]
    fn parse_models_should_read_vllm_max_model_len() {
        let body = br#"{"data":[{"id":"m","max_model_len":32768}]}"#;
        let models = parse_models(body).unwrap_or_default();
        assert_eq!(models[0].context_length, Some(32_768));
    }

    #[test]
    fn parse_models_should_ignore_a_context_length_that_is_not_a_count() {
        let body = br#"{"data":[{"id":"m","context_length":"long"}]}"#;
        let models = parse_models(body).unwrap_or_default();
        assert_eq!(models[0].context_length, None);
    }

    #[test]
    fn parse_models_should_reject_a_web_page() {
        let result = parse_models(b"<!doctype html><title>Open WebUI</title>");
        assert!(matches!(result, Err(AppError::Ai(msg)) if msg.contains("list of models")));
    }

    #[test]
    fn error_message_should_prefer_error_message() {
        let body = json!({"error": {"message": "Invalid model", "type": "invalid_request_error"}});
        assert_eq!(error_message(&body).as_deref(), Some("Invalid model"));
    }

    #[test]
    fn error_message_should_take_error_as_a_string() {
        assert_eq!(
            error_message(&json!({"error": "quota exceeded"})).as_deref(),
            Some("quota exceeded")
        );
    }

    #[test]
    fn error_message_should_take_fastapi_detail() {
        assert_eq!(
            error_message(&json!({"detail": "modelo desconocido: x"})).as_deref(),
            Some("modelo desconocido: x")
        );
    }

    #[test]
    fn error_message_should_take_a_top_level_message() {
        let body = json!({"code": 500, "message": "context size exceeded", "type": "server_error"});
        assert_eq!(
            error_message(&body).as_deref(),
            Some("context size exceeded")
        );
    }

    #[test]
    fn error_message_should_render_structured_detail_as_json() {
        let body = json!({"detail": [{"loc": ["body", "model"], "msg": "Field required"}]});
        assert_eq!(
            error_message(&body).as_deref(),
            Some(r#"[{"loc":["body","model"],"msg":"Field required"}]"#)
        );
    }

    #[test]
    fn error_message_should_be_none_without_a_known_field() {
        assert_eq!(error_message(&json!({"error": {"code": 400}})), None);
    }

    #[test]
    fn body_message_should_fall_back_to_the_text() {
        assert_eq!(
            body_message(b"  upstream\n  timed out  ").as_deref(),
            Some("upstream timed out")
        );
    }

    #[test]
    fn body_message_should_fall_back_to_json_without_a_message() {
        assert_eq!(
            body_message(br#"{"error":{"code":400}}"#).as_deref(),
            Some(r#"{"error":{"code":400}}"#)
        );
    }

    #[test]
    fn body_message_should_be_none_for_an_empty_body() {
        assert_eq!(body_message(b" \r\n"), None);
    }

    #[test]
    fn tidy_should_cut_long_text_on_a_character_boundary() {
        let long = "é".repeat(MAX_MESSAGE_CHARS + 50);
        let tidied = tidy(&long).unwrap_or_default();
        assert_eq!(tidied.chars().count(), MAX_MESSAGE_CHARS + 1);
    }

    #[test]
    fn tidy_should_keep_short_text_whole() {
        let text = "x".repeat(MAX_MESSAGE_CHARS);
        assert_eq!(tidy(&text), Some(text));
    }
}
