//! Assembling an answer from a streamed (`text/event-stream`) or complete
//! (`application/json`) chat completion.
//!
//! [`SseDecoder`] turns network chunks, split anywhere, into event payloads;
//! [`ReplyBuilder`] applies each `chat.completion.chunk` to the answer so far
//! and reports progress as [`AiEvent`]s.

use super::protocol::{self, AiEvent, AiReply, ToolCall};
use crate::error::AppError;
use serde_json::Value;
use std::borrow::Cow;

const NOTHING_READABLE: &str = "The AI service ended its answer without sending anything 短刀 could read. Check the address in Settings.";

/// One server-sent event Tantou acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SseEvent {
    /// The `data` lines of an event, joined by newlines.
    Data(String),
    /// `error:` lines, which llama.cpp sends when generation fails mid-stream.
    Error(String),
}

/// Splits a `text/event-stream` body into events, whatever the network chunking.
///
/// Lines end in LF, CRLF or CR (also when a CRLF is split between chunks) and
/// are decoded as UTF-8 only once complete, so a character split between
/// chunks survives. A blank line ends an event; `:` lines are keep-alive
/// comments and fields other than `data` and `error` are ignored.
#[derive(Debug, Default)]
pub struct SseDecoder {
    /// Bytes of the line still being received.
    line: Vec<u8>,
    /// The previous chunk ended in CR: an LF opening this one belongs to it.
    after_cr: bool,
    /// At least one line was read (a byte order mark can only open the first).
    started: bool,
    data: Option<String>,
    error: Option<String>,
}

impl SseDecoder {
    /// Takes the next network chunk; returns the events it completed.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        let mut events = Vec::new();
        for &byte in bytes {
            if std::mem::take(&mut self.after_cr) && byte == b'\n' {
                continue;
            }
            match byte {
                b'\n' => self.end_line(&mut events),
                b'\r' => {
                    self.after_cr = true;
                    self.end_line(&mut events);
                }
                _ => self.line.push(byte),
            }
        }
        events
    }

    /// The body ended: an event missing its closing blank line still counts.
    pub fn finish(&mut self) -> Vec<SseEvent> {
        let mut events = Vec::new();
        if !self.line.is_empty() {
            self.end_line(&mut events);
        }
        self.dispatch(&mut events);
        events
    }

    fn end_line(&mut self, events: &mut Vec<SseEvent>) {
        let bytes = std::mem::take(&mut self.line);
        let decoded = String::from_utf8_lossy(&bytes);
        let line = if std::mem::replace(&mut self.started, true) {
            decoded.as_ref()
        } else {
            decoded.trim_start_matches('\u{feff}')
        };
        if line.is_empty() {
            self.dispatch(events);
            return;
        }
        if line.starts_with(':') {
            return;
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };
        match field {
            "data" => append_line(&mut self.data, value),
            "error" => append_line(&mut self.error, value),
            _ => {}
        }
    }

    fn dispatch(&mut self, events: &mut Vec<SseEvent>) {
        if let Some(error) = self.error.take() {
            events.push(SseEvent::Error(error));
        }
        if let Some(data) = self.data.take() {
            events.push(SseEvent::Data(data));
        }
    }
}

fn append_line(buffer: &mut Option<String>, value: &str) {
    match buffer {
        Some(text) => {
            text.push('\n');
            text.push_str(value);
        }
        None => *buffer = Some(value.to_owned()),
    }
}

/// Whether to keep reading the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Continue,
    /// `data: [DONE]`: the answer is complete.
    Done,
}

/// The answer so far.
#[derive(Debug, Default)]
pub struct ReplyBuilder {
    content: String,
    tool_calls: Vec<PendingToolCall>,
    finish_reason: Option<String>,
    /// A chunk or completion was understood (an answer may be empty, but not absent).
    received: bool,
}

/// A tool call whose pieces are still arriving.
#[derive(Debug, Default)]
struct PendingToolCall {
    index: Option<u64>,
    id: String,
    name: String,
    arguments: String,
}

impl ReplyBuilder {
    /// Applies the events of one network chunk, stopping at `[DONE]`.
    pub fn push_events(
        &mut self,
        events: Vec<SseEvent>,
        emit: &mut dyn FnMut(AiEvent),
    ) -> Result<Flow, AppError> {
        for event in events {
            if self.push_event(event, emit)? == Flow::Done {
                return Ok(Flow::Done);
            }
        }
        Ok(Flow::Continue)
    }

    fn push_event(
        &mut self,
        event: SseEvent,
        emit: &mut dyn FnMut(AiEvent),
    ) -> Result<Flow, AppError> {
        match event {
            SseEvent::Error(payload) => Err(service_error(
                serde_json::from_str::<Value>(&payload)
                    .ok()
                    .and_then(|value| protocol::error_message(&value))
                    .or_else(|| protocol::tidy(&payload)),
            )),
            SseEvent::Data(payload) if payload.trim() == "[DONE]" => Ok(Flow::Done),
            SseEvent::Data(payload) => {
                // A payload that isn't JSON carries nothing Tantou can show; skip it.
                if let Ok(chunk) = serde_json::from_str::<Value>(&payload) {
                    self.push_chunk(&chunk, emit)?;
                }
                Ok(Flow::Continue)
            }
        }
    }

    /// Applies one `chat.completion.chunk`; an `error` object in it fails the answer.
    pub fn push_chunk(
        &mut self,
        chunk: &Value,
        emit: &mut dyn FnMut(AiEvent),
    ) -> Result<(), AppError> {
        check_error(chunk)?;
        self.received = true;
        if let Some(choice) = first_choice(chunk) {
            if let Some(delta) = choice.get("delta") {
                self.apply(delta, false, emit);
            }
            self.note_finish(choice);
        }
        Ok(())
    }

    /// Applies a complete `chat.completion` (the server ignored `stream`),
    /// reporting it as one burst of events so the front end shows it the same way.
    pub fn push_completion(
        &mut self,
        completion: &Value,
        emit: &mut dyn FnMut(AiEvent),
    ) -> Result<(), AppError> {
        check_error(completion)?;
        if let Some(choice) = first_choice(completion) {
            self.received = true;
            if let Some(message) = choice.get("message") {
                self.apply(message, true, emit);
            }
            self.note_finish(choice);
        }
        Ok(())
    }

    /// The finished answer. Tool calls the server sent without an id get `call_<n>`.
    pub fn finish(self) -> Result<AiReply, AppError> {
        if !self.received {
            return Err(AppError::Ai(NOTHING_READABLE.into()));
        }
        let tool_calls = self
            .tool_calls
            .into_iter()
            .enumerate()
            .map(|(n, call)| ToolCall {
                id: if call.id.is_empty() {
                    format!("call_{n}")
                } else {
                    call.id
                },
                name: call.name,
                arguments: call.arguments,
            })
            .collect();
        Ok(AiReply {
            content: self.content,
            tool_calls,
            finish_reason: self.finish_reason,
        })
    }

    /// Applies a streamed `delta`, or a complete `message` (`positional`: its
    /// tool calls come in order, without `index`).
    fn apply(&mut self, delta: &Value, positional: bool, emit: &mut dyn FnMut(AiEvent)) {
        if let Some(text) = text_field(delta, "content") {
            self.content.push_str(text);
            emit(AiEvent::Text {
                delta: text.to_owned(),
            });
        }
        // llama.cpp and DeepSeek send `reasoning_content`, vLLM and OpenRouter
        // `reasoning`; a server that sends both sends the same text twice.
        if let Some(text) =
            text_field(delta, "reasoning_content").or_else(|| text_field(delta, "reasoning"))
        {
            emit(AiEvent::Reasoning {
                delta: text.to_owned(),
            });
        }
        let calls = delta.get("tool_calls").and_then(Value::as_array);
        for (position, call) in calls.into_iter().flatten().enumerate() {
            let fallback_index = if positional {
                u64::try_from(position).ok()
            } else {
                None
            };
            self.apply_tool_call(call, fallback_index, emit);
        }
    }

    /// Adds one piece of a tool call. The id, name and arguments may each come
    /// in pieces; the name is announced as soon as it starts.
    fn apply_tool_call(
        &mut self,
        piece: &Value,
        fallback_index: Option<u64>,
        emit: &mut dyn FnMut(AiEvent),
    ) {
        let index = piece
            .get("index")
            .and_then(Value::as_u64)
            .or(fallback_index);
        let id = text_field(piece, "id");
        let function = piece.get("function");
        let name = function.and_then(|f| text_field(f, "name"));
        let arguments = function
            .and_then(|f| f.get("arguments"))
            .map(arguments_text);
        let call = self.tool_call_for(index, id);
        if let Some(id) = id {
            add_piece(&mut call.id, id);
        }
        if let Some(name) = name {
            let first = call.name.is_empty();
            add_piece(&mut call.name, name);
            if first {
                emit(AiEvent::ToolCall {
                    name: call.name.clone(),
                });
            }
        }
        if let Some(arguments) = arguments {
            call.arguments.push_str(&arguments);
        }
    }

    /// The call a piece belongs to: by `index`, else by `id` (servers that omit
    /// `index`), else the latest call; a new call when none matches.
    fn tool_call_for(&mut self, index: Option<u64>, id: Option<&str>) -> &mut PendingToolCall {
        let found = match (index, id) {
            (Some(index), _) => self.tool_calls.iter().position(|c| c.index == Some(index)),
            (None, Some(id)) => self.tool_calls.iter().position(|c| c.id == id),
            (None, None) => self.tool_calls.len().checked_sub(1),
        };
        let position = found.unwrap_or_else(|| {
            self.tool_calls.push(PendingToolCall {
                index,
                ..PendingToolCall::default()
            });
            self.tool_calls.len() - 1
        });
        &mut self.tool_calls[position]
    }

    fn note_finish(&mut self, choice: &Value) {
        if let Some(reason) = text_field(choice, "finish_reason") {
            self.finish_reason = Some(reason.to_owned());
        }
    }
}

/// Adds a piece of an id or name. Some servers repeat the whole value in every
/// chunk instead of sending pieces; a repeat isn't added twice.
fn add_piece(value: &mut String, piece: &str) {
    if value != piece {
        value.push_str(piece);
    }
}

/// Arguments are JSON text; a server that sends them as a JSON object gets it written out.
fn arguments_text(value: &Value) -> Cow<'_, str> {
    match value {
        Value::String(text) => Cow::Borrowed(text),
        Value::Null => Cow::Borrowed(""),
        other => Cow::Owned(other.to_string()),
    }
}

/// A non-empty string field.
fn text_field<'v>(value: &'v Value, key: &str) -> Option<&'v str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

fn first_choice(chunk: &Value) -> Option<&Value> {
    chunk.get("choices")?.as_array()?.first()
}

/// Fails on `{"error": ...}`, which servers and gateways send instead of a chunk.
fn check_error(value: &Value) -> Result<(), AppError> {
    match value.get("error") {
        Some(error) if !error.is_null() => Err(service_error(
            protocol::error_message(value).or_else(|| protocol::tidy(&error.to_string())),
        )),
        _ => Ok(()),
    }
}

fn service_error(message: Option<String>) -> AppError {
    AppError::Ai(match message {
        Some(message) => format!("The AI service reported an error: {message}"),
        None => "The AI service reported an error.".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Captured from a llama.cpp server: a thinking model calling `ping`.
    const QWEN_TOOL_CALL: &[u8] = include_bytes!("testdata/qwen-tool-call.sse");

    fn decode_whole(body: &[u8]) -> Vec<SseEvent> {
        let mut decoder = SseDecoder::default();
        let mut events = decoder.push(body);
        events.extend(decoder.finish());
        events
    }

    fn decode_pieces(pieces: &[&[u8]]) -> Vec<SseEvent> {
        let mut decoder = SseDecoder::default();
        let mut events: Vec<SseEvent> = pieces.iter().flat_map(|p| decoder.push(p)).collect();
        events.extend(decoder.finish());
        events
    }

    fn data(text: &str) -> SseEvent {
        SseEvent::Data(text.into())
    }

    /// Feeds a whole stream through decoder and builder, one piece at a time.
    fn assemble(pieces: &[&[u8]]) -> (Result<AiReply, AppError>, Vec<AiEvent>) {
        let mut decoder = SseDecoder::default();
        let mut reply = ReplyBuilder::default();
        let mut events = Vec::new();
        let mut emit = |event: AiEvent| events.push(event);
        let mut result = Ok(Flow::Continue);
        for piece in pieces {
            result = reply.push_events(decoder.push(piece), &mut emit);
            if !matches!(result, Ok(Flow::Continue)) {
                break;
            }
        }
        if matches!(result, Ok(Flow::Continue)) {
            result = reply.push_events(decoder.finish(), &mut emit);
        }
        let outcome = result.and_then(|_| reply.finish());
        (outcome, events)
    }

    /// Splits `bytes` into pieces of 1 to 17 bytes, sized by a fixed xorshift
    /// sequence so every run splits the same way.
    fn ragged_pieces(bytes: &[u8], seed: u32) -> Vec<&[u8]> {
        let mut state = seed.max(1);
        let mut rest = bytes;
        let mut pieces = Vec::new();
        while !rest.is_empty() {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let size = usize::try_from(state % 17).unwrap_or(0) + 1;
            let (piece, tail) = rest.split_at(size.min(rest.len()));
            pieces.push(piece);
            rest = tail;
        }
        pieces
    }

    fn sse(chunks: &[Value]) -> String {
        let mut body: String = chunks.iter().map(|c| format!("data: {c}\n\n")).collect();
        body.push_str("data: [DONE]\n\n");
        body
    }

    fn delta(delta: Value) -> Value {
        json!({"choices": [{"index": 0, "delta": delta, "finish_reason": null}]})
    }

    fn finish(reason: &str) -> Value {
        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": reason}]})
    }

    fn tool_piece(index: u64, id: Option<&str>, name: Option<&str>, arguments: &str) -> Value {
        let mut function = json!({ "arguments": arguments });
        if let Some(name) = name {
            function["name"] = json!(name);
        }
        let mut piece = json!({"index": index, "function": function});
        if let Some(id) = id {
            piece["id"] = json!(id);
            piece["type"] = json!("function");
        }
        delta(json!({ "tool_calls": [piece] }))
    }

    fn call(id: &str, name: &str, arguments: &str) -> ToolCall {
        ToolCall {
            id: id.into(),
            name: name.into(),
            arguments: arguments.into(),
        }
    }

    const MIXED: &[u8] = b": keep-alive\r\n\
data: {\"a\":\"\xc3\xb1and\xc3\xba\"}\r\n\
\r\n\
event: message\n\
data: first line\n\
data: second line\n\
\n\
data:no-space\r\r\
data: [DONE]";

    #[test]
    fn decoder_should_read_events_comments_and_line_endings() {
        assert_eq!(
            decode_whole(MIXED),
            vec![
                data("{\"a\":\"ñandú\"}"),
                data("first line\nsecond line"),
                data("no-space"),
                data("[DONE]"),
            ]
        );
    }

    #[test]
    fn decoder_should_give_the_same_events_wherever_the_body_is_split() {
        let whole = decode_whole(MIXED);
        let split: Vec<Vec<SseEvent>> = (0..=MIXED.len())
            .map(|at| decode_pieces(&[&MIXED[..at], &MIXED[at..]]))
            .collect();
        assert_eq!(split, vec![whole; MIXED.len() + 1]);
    }

    #[test]
    fn decoder_should_cope_with_one_byte_at_a_time() {
        let bytes: Vec<&[u8]> = MIXED.chunks(1).collect();
        assert_eq!(decode_pieces(&bytes), decode_whole(MIXED));
    }

    #[test]
    fn decoder_should_not_end_an_event_at_a_split_crlf() {
        let events = decode_pieces(&[b"data: a\r", b"\ndata: b\r\n\r\n"]);
        assert_eq!(events, vec![data("a\nb")]);
    }

    #[test]
    fn decoder_should_report_llama_cpp_error_lines() {
        let events = decode_whole(b"error: {\"message\":\"boom\"}\n\n");
        assert_eq!(
            events,
            vec![SseEvent::Error("{\"message\":\"boom\"}".into())]
        );
    }

    #[test]
    fn decoder_should_skip_a_leading_byte_order_mark() {
        assert_eq!(decode_whole(b"\xef\xbb\xbfdata: x\n\n"), vec![data("x")]);
    }

    #[test]
    fn decoder_should_flush_an_event_without_a_closing_blank_line() {
        let mut decoder = SseDecoder::default();
        let early = decoder.push(b"data: x");
        assert_eq!((early, decoder.finish()), (vec![], vec![data("x")]));
    }

    #[test]
    fn builder_should_stream_text_into_events_and_content() {
        let body = sse(&[
            delta(json!({"role": "assistant", "content": null})),
            delta(json!({"content": "Hola"})),
            delta(json!({"content": ", mundo"})),
            finish("stop"),
        ]);
        let (reply, events) = assemble(&[body.as_bytes()]);
        assert_eq!(
            (reply.ok(), events),
            (
                Some(AiReply {
                    content: "Hola, mundo".into(),
                    tool_calls: vec![],
                    finish_reason: Some("stop".into()),
                }),
                vec![
                    AiEvent::Text {
                        delta: "Hola".into()
                    },
                    AiEvent::Text {
                        delta: ", mundo".into()
                    },
                ]
            )
        );
    }

    #[test]
    fn builder_should_report_reasoning_without_adding_it_to_the_answer() {
        let body = sse(&[
            delta(json!({"reasoning_content": "Thinking"})),
            delta(json!({"reasoning": " more"})),
            delta(json!({"content": "Done"})),
        ]);
        let (reply, events) = assemble(&[body.as_bytes()]);
        assert_eq!(
            (reply.map(|r| r.content).ok(), events),
            (
                Some("Done".into()),
                vec![
                    AiEvent::Reasoning {
                        delta: "Thinking".into()
                    },
                    AiEvent::Reasoning {
                        delta: " more".into()
                    },
                    AiEvent::Text {
                        delta: "Done".into()
                    },
                ]
            )
        );
    }

    #[test]
    fn builder_should_report_reasoning_sent_under_both_names_once() {
        let body = sse(&[delta(
            json!({"reasoning_content": "Hmm", "reasoning": "Hmm"}),
        )]);
        let (_, events) = assemble(&[body.as_bytes()]);
        assert_eq!(
            events,
            vec![AiEvent::Reasoning {
                delta: "Hmm".into()
            }]
        );
    }

    #[test]
    fn builder_should_assemble_two_tool_calls_from_pieces() {
        let body = sse(&[
            tool_piece(0, Some("call_a"), Some("add_text"), ""),
            tool_piece(0, None, None, "{\"page\":"),
            tool_piece(1, None, Some("delete_page"), "{\"page\""),
            tool_piece(0, None, None, "1}"),
            tool_piece(1, None, None, ":2}"),
            finish("tool_calls"),
        ]);
        let (reply, _) = assemble(&[body.as_bytes()]);
        assert_eq!(
            reply.map(|r| r.tool_calls).ok(),
            Some(vec![
                call("call_a", "add_text", "{\"page\":1}"),
                call("call_1", "delete_page", "{\"page\":2}"),
            ])
        );
    }

    #[test]
    fn builder_should_announce_each_tool_call_once() {
        let body = sse(&[
            tool_piece(0, Some("call_a"), Some("add_text"), ""),
            tool_piece(0, None, None, "{}"),
            tool_piece(1, Some("call_b"), Some("delete_page"), "{}"),
        ]);
        let (_, events) = assemble(&[body.as_bytes()]);
        assert_eq!(
            events,
            vec![
                AiEvent::ToolCall {
                    name: "add_text".into()
                },
                AiEvent::ToolCall {
                    name: "delete_page".into()
                },
            ]
        );
    }

    #[test]
    fn builder_should_number_tool_calls_that_have_no_id() {
        let body = sse(&[
            tool_piece(0, None, Some("first"), "{}"),
            tool_piece(1, None, Some("second"), "{}"),
        ]);
        let (reply, _) = assemble(&[body.as_bytes()]);
        let ids: Vec<String> = reply
            .map(|r| r.tool_calls.into_iter().map(|c| c.id).collect())
            .unwrap_or_default();
        assert_eq!(ids, vec!["call_0", "call_1"]);
    }

    #[test]
    fn builder_should_match_pieces_by_id_when_the_server_omits_index() {
        let pieces = [
            json!({"id": "a", "function": {"name": "first", "arguments": "{\"x\":"}}),
            json!({"id": "b", "function": {"name": "second", "arguments": "{}"}}),
            json!({"id": "a", "function": {"arguments": "1}"}}),
        ];
        let body = sse(&pieces.map(|p| delta(json!({ "tool_calls": [p] }))));
        let (reply, _) = assemble(&[body.as_bytes()]);
        assert_eq!(
            reply.map(|r| r.tool_calls).ok(),
            Some(vec![
                call("a", "first", "{\"x\":1}"),
                call("b", "second", "{}")
            ])
        );
    }

    #[test]
    fn builder_should_not_double_an_id_and_name_repeated_in_every_piece() {
        let body = sse(&[
            tool_piece(0, Some("call_a"), Some("ping"), "{\"v\":"),
            tool_piece(0, Some("call_a"), Some("ping"), "7}"),
        ]);
        let (reply, _) = assemble(&[body.as_bytes()]);
        assert_eq!(
            reply.map(|r| r.tool_calls).ok(),
            Some(vec![call("call_a", "ping", "{\"v\":7}")])
        );
    }

    #[test]
    fn builder_should_keep_the_last_finish_reason() {
        let body = sse(&[delta(json!({"content": "x"})), finish("length")]);
        let (reply, _) = assemble(&[body.as_bytes()]);
        assert_eq!(
            reply.ok().and_then(|r| r.finish_reason).as_deref(),
            Some("length")
        );
    }

    #[test]
    fn builder_should_stop_reading_at_done() {
        let body = b"data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\n\
data: [DONE]\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\"b\"}}]}\n\n";
        let (reply, _) = assemble(&[body]);
        assert_eq!(reply.map(|r| r.content).ok().as_deref(), Some("a"));
    }

    #[test]
    fn builder_should_fail_on_an_error_chunk() {
        let body = sse(&[
            delta(json!({"content": "partial"})),
            json!({"error": {"type": "timeout", "message": "se agoto el limite de 300 s"}}),
        ]);
        let (reply, _) = assemble(&[body.as_bytes()]);
        assert_eq!(
            reply.err().map(|e| e.to_string()).as_deref(),
            Some("The AI service reported an error: se agoto el limite de 300 s")
        );
    }

    #[test]
    fn builder_should_fail_on_an_error_line() {
        let body =
            b"error: {\"code\":500,\"message\":\"context exceeded\",\"type\":\"server_error\"}\n\n";
        let (reply, _) = assemble(&[body]);
        assert_eq!(
            reply.err().map(|e| e.to_string()).as_deref(),
            Some("The AI service reported an error: context exceeded")
        );
    }

    #[test]
    fn builder_should_skip_payloads_that_are_not_json() {
        let body = b"data: ping\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n";
        let (reply, _) = assemble(&[body]);
        assert_eq!(reply.map(|r| r.content).ok().as_deref(), Some("ok"));
    }

    #[test]
    fn builder_should_fail_when_nothing_readable_arrived() {
        let (reply, _) = assemble(&[b"<html><body>Not an API</body></html>"]);
        assert_eq!(
            reply.err().map(|e| e.to_string()).as_deref(),
            Some(NOTHING_READABLE)
        );
    }

    #[test]
    fn builder_should_read_a_complete_completion() {
        let completion = json!({
            "choices": [{
                "index": 0,
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": "Let me check.",
                    "reasoning_content": "Need the page count.",
                    "tool_calls": [
                        {"id": "c1", "type": "function", "function": {"name": "count_pages", "arguments": "{}"}},
                        {"type": "function", "function": {"name": "ping", "arguments": {"value": 7}}}
                    ]
                }
            }]
        });
        let mut builder = ReplyBuilder::default();
        let mut events = Vec::new();
        let pushed = builder.push_completion(&completion, &mut |e| events.push(e));
        assert_eq!(
            (pushed.and_then(|()| builder.finish()).ok(), events),
            (
                Some(AiReply {
                    content: "Let me check.".into(),
                    tool_calls: vec![
                        call("c1", "count_pages", "{}"),
                        call("call_1", "ping", "{\"value\":7}"),
                    ],
                    finish_reason: Some("tool_calls".into()),
                }),
                vec![
                    AiEvent::Text {
                        delta: "Let me check.".into()
                    },
                    AiEvent::Reasoning {
                        delta: "Need the page count.".into()
                    },
                    AiEvent::ToolCall {
                        name: "count_pages".into()
                    },
                    AiEvent::ToolCall {
                        name: "ping".into()
                    },
                ]
            )
        );
    }

    #[test]
    fn builder_should_fail_on_a_completion_without_choices() {
        let mut builder = ReplyBuilder::default();
        let pushed = builder.push_completion(&json!({"object": "list"}), &mut |_| {});
        assert!(pushed.and_then(|()| builder.finish()).is_err());
    }

    #[test]
    fn fixture_should_yield_one_ping_call_however_it_is_chunked() {
        let expected = AiReply {
            content: String::new(),
            tool_calls: vec![call(
                "HVrnfviQVe85Yox093f3NrZ8mOvu2pO4",
                "ping",
                "{\"value\":7}",
            )],
            finish_reason: Some("tool_calls".into()),
        };
        let replies: Vec<Option<AiReply>> = (1..=16)
            .map(|seed| assemble(&ragged_pieces(QWEN_TOOL_CALL, seed)).0.ok())
            .collect();
        assert_eq!(replies, vec![Some(expected); 16]);
    }

    #[test]
    fn fixture_should_stream_the_reasoning() {
        let (_, events) = assemble(&ragged_pieces(QWEN_TOOL_CALL, 7));
        let reasoning: String = events
            .iter()
            .filter_map(|event| match event {
                AiEvent::Reasoning { delta } => Some(delta.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            reasoning,
            "The user is asking me to call the ping tool with the value 7, and to not write anything else."
        );
    }

    #[test]
    fn fixture_should_announce_the_call_and_send_no_text() {
        let (_, events) = assemble(&ragged_pieces(QWEN_TOOL_CALL, 3));
        let others: Vec<AiEvent> = events
            .into_iter()
            .filter(|event| !matches!(event, AiEvent::Reasoning { .. }))
            .collect();
        assert_eq!(
            others,
            vec![AiEvent::ToolCall {
                name: "ping".into()
            }]
        );
    }
}
