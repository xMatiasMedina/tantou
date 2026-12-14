//! A small MCP server on 127.0.0.1 that offers the assistant's PDF tools
//! (read pages, fill form fields, add text…) to whichever agent runs. Every
//! conversation gets its own secret path, so only that conversation's agent
//! session can call them, and each call goes to the window that asked.
//!
//! It answers the MCP versions the agents speak: the stateless 2026-07-28
//! (`server/discover`, then plain requests) and the older ones that start
//! with `initialize`. Plain JSON responses only: no event streams.

use super::rpc::BoxFuture;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// Runs a tool for one conversation: `Ok(text)` or `Err(text)` (a failed tool,
/// reported to the model, not a protocol error).
pub type Runner = Arc<dyn Fn(String, Value) -> BoxFuture<Result<String, String>> + Send + Sync>;

struct Route {
    tools: Vec<Value>,
    run: Runner,
}

type Routes = Arc<Mutex<HashMap<String, Route>>>;

/// The running server.
pub struct ToolServer {
    port: u16,
    routes: Routes,
}

const MODERN: &str = "2026-07-28";
const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const MAX_REQUEST: usize = 8 << 20;

impl ToolServer {
    pub async fn start() -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let routes: Routes = Arc::default();
        let shared = Arc::clone(&routes);
        tauri::async_runtime::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let routes = Arc::clone(&shared);
                tauri::async_runtime::spawn(async move {
                    let _ = serve(stream, routes).await;
                });
            }
        });
        Ok(Self { port, routes })
    }

    /// Offers `tools` (the assistant's definitions: name, description,
    /// parameters) under a new secret path; returns its URL.
    pub fn open(&self, tools: &[Value], run: Runner) -> (String, String) {
        let token = random_token();
        let tools = tools
            .iter()
            .map(|t| {
                json!({
                    "name": t.get("name").cloned().unwrap_or(Value::Null),
                    "description": t.get("description").cloned().unwrap_or(Value::Null),
                    "inputSchema": t.get("parameters").cloned().unwrap_or_else(|| json!({"type": "object"})),
                })
            })
            .collect();
        lock(&self.routes).insert(token.clone(), Route { tools, run });
        (format!("http://127.0.0.1:{}/mcp/{token}", self.port), token)
    }

    pub fn close(&self, token: &str) {
        lock(&self.routes).remove(token);
    }
}

fn lock(routes: &Routes) -> std::sync::MutexGuard<'_, HashMap<String, Route>> {
    routes
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn random_token() -> String {
    // 128 bits from the OS (via the hasher's random keys) and the clock.
    use std::hash::{BuildHasher, RandomState};
    let a = RandomState::new().hash_one(std::time::SystemTime::now());
    let b = RandomState::new().hash_one(std::process::id());
    format!("{a:016x}{b:016x}")
}

/// One HTTP/1.1 connection: requests one after another until it closes.
async fn serve(mut stream: TcpStream, routes: Routes) -> std::io::Result<()> {
    let mut buffer = Vec::new();
    loop {
        let Some((head_end, head)) = read_head(&mut stream, &mut buffer).await? else {
            return Ok(());
        };
        let length = header(&head, "content-length")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        if length > MAX_REQUEST {
            return respond(&mut stream, "413 Payload Too Large", None).await;
        }
        while buffer.len() < head_end + length {
            let mut chunk = [0u8; 16 * 1024];
            let n = stream.read(&mut chunk).await?;
            if n == 0 {
                return Ok(());
            }
            buffer.extend_from_slice(&chunk[..n]);
        }
        let body: Vec<u8> = buffer.drain(..head_end + length).skip(head_end).collect();
        let mut parts = head.lines().next().unwrap_or_default().split_whitespace();
        let (method, path) = (
            parts.next().unwrap_or_default(),
            parts.next().unwrap_or_default(),
        );
        let token = path.strip_prefix("/mcp/").unwrap_or_default().to_owned();
        let route = lock(&routes)
            .get(&token)
            .map(|r| (r.tools.clone(), Arc::clone(&r.run)));
        let Some((tools, run)) = route else {
            respond(&mut stream, "404 Not Found", None).await?;
            continue;
        };
        if method != "POST" {
            // No server-to-client event stream: tools answer in the response.
            respond(&mut stream, "405 Method Not Allowed", None).await?;
            continue;
        }
        let Ok(message) = serde_json::from_slice::<Value>(&body) else {
            let error = json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "Parse error"}});
            respond(&mut stream, "400 Bad Request", Some(&error)).await?;
            continue;
        };
        match answer(&message, &tools, &run).await {
            Some(reply) => respond(&mut stream, "200 OK", Some(&reply)).await?,
            None => respond(&mut stream, "202 Accepted", None).await?,
        }
    }
}

/// Reads up to the end of the next request's headers. `None` when the
/// client closed the connection between requests.
async fn read_head(
    stream: &mut TcpStream,
    buffer: &mut Vec<u8>,
) -> std::io::Result<Option<(usize, String)>> {
    loop {
        if let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            return Ok(Some((
                end + 4,
                String::from_utf8_lossy(&buffer[..end]).into_owned(),
            )));
        }
        if buffer.len() > 64 * 1024 {
            return Ok(None);
        }
        let mut chunk = [0u8; 16 * 1024];
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(None);
        }
        buffer.extend_from_slice(&chunk[..n]);
    }
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

async fn respond(
    stream: &mut TcpStream,
    status: &str,
    body: Option<&Value>,
) -> std::io::Result<()> {
    let body = body
        .map(|b| serde_json::to_vec(b).unwrap_or_default())
        .unwrap_or_default();
    let kind = if body.is_empty() {
        ""
    } else {
        "Content-Type: application/json\r\n"
    };
    let mut message = format!(
        "HTTP/1.1 {status}\r\n{kind}Content-Length: {}\r\nConnection: keep-alive\r\n\r\n",
        body.len()
    )
    .into_bytes();
    message.extend_from_slice(&body);
    stream.write_all(&message).await?;
    stream.flush().await
}

/// The JSON-RPC answer to one MCP message; `None` for a notification.
pub async fn answer(message: &Value, tools: &[Value], run: &Runner) -> Option<Value> {
    let id = message.get("id")?.clone();
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let server_info = json!({"name": "tantou", "version": env!("CARGO_PKG_VERSION")});
    let result = match method {
        "server/discover" => Ok(json!({
            "resultType": "complete",
            "supportedVersions": [MODERN, LEGACY[0], LEGACY[1], LEGACY[2]],
            "capabilities": {"tools": {}},
            "_meta": {"io.modelcontextprotocol/serverInfo": server_info},
            "ttlMs": 0,
            "cacheScope": "private",
        })),
        "initialize" => {
            let asked = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let version = LEGACY
                .iter()
                .find(|v| **v == asked)
                .copied()
                .unwrap_or(LEGACY[1]);
            Ok(
                json!({"protocolVersion": version, "capabilities": {"tools": {}}, "serverInfo": server_info}),
            )
        }
        "ping" => Ok(json!({"resultType": "complete"})),
        "tools/list" => Ok(
            json!({"resultType": "complete", "tools": tools, "ttlMs": 0, "cacheScope": "private"}),
        ),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if tools.iter().any(|t| t["name"] == name.as_str()) {
                let arguments = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let (text, failed) = match run(name, arguments).await {
                    Ok(text) => (text, false),
                    Err(text) => (text, true),
                };
                Ok(
                    json!({"resultType": "complete", "content": [{"type": "text", "text": text}], "isError": failed}),
                )
            } else {
                Err((-32602, format!("Unknown tool: {name}")))
            }
        }
        _ => Err((-32601, format!("Method not found: {method}"))),
    };
    Some(match result {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err((code, message)) => {
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defs() -> Vec<Value> {
        vec![json!({"name": "go_to_page", "description": "d", "inputSchema": {"type": "object"}})]
    }

    fn runner() -> Runner {
        Arc::new(|name, args| {
            Box::pin(async move {
                if args["page"] == 0 {
                    Err("no page 0".into())
                } else {
                    Ok(format!("{name} {}", args["page"]))
                }
            })
        })
    }

    async fn ask(message: Value) -> Option<Value> {
        answer(&message, &defs(), &runner()).await
    }

    #[tokio::test]
    async fn discover_should_offer_the_modern_version_and_tools() {
        let reply = ask(json!({"jsonrpc": "2.0", "id": 1, "method": "server/discover"}))
            .await
            .unwrap_or_default();
        assert_eq!(
            (
                reply["result"]["supportedVersions"][0].clone(),
                reply["result"]["capabilities"]["tools"].clone()
            ),
            (json!(MODERN), json!({}))
        );
    }

    #[tokio::test]
    async fn initialize_should_echo_a_known_version() {
        let reply = ask(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}})).await.unwrap_or_default();
        assert_eq!(reply["result"]["protocolVersion"], "2025-03-26");
    }

    #[tokio::test]
    async fn tools_call_should_run_the_tool_and_report_failures_as_tool_errors() {
        let ok = ask(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "go_to_page", "arguments": {"page": 3}}})).await.unwrap_or_default();
        let failed = ask(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "go_to_page", "arguments": {"page": 0}}})).await.unwrap_or_default();
        assert_eq!(
            (
                ok["result"]["content"][0]["text"].clone(),
                failed["result"]["isError"].clone()
            ),
            (json!("go_to_page 3"), json!(true))
        );
    }

    #[tokio::test]
    async fn notifications_should_get_no_answer_and_unknown_tools_an_error() {
        let note = ask(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await;
        let unknown = ask(
            json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "rm"}}),
        )
        .await
        .unwrap_or_default();
        assert_eq!(
            (note, unknown["error"]["code"].clone()),
            (None, json!(-32602))
        );
    }

    #[tokio::test]
    async fn the_server_should_answer_over_http_only_on_an_open_path() {
        let server = ToolServer::start().await.expect("start");
        let (url, token) = server.open(
            &[json!({"name": "go_to_page", "description": "d", "parameters": {"type": "object"}})],
            runner(),
        );
        let post = |url: String| async move {
            let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
            let rest = url.strip_prefix("http://").unwrap_or_default();
            let (host, path) = rest.split_once('/').unwrap_or_default();
            let mut stream = TcpStream::connect(host).await.expect("connect");
            let request = format!(
                "POST /{path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(request.as_bytes()).await.expect("write");
            // Read until the whole body is in: headers, then Content-Length bytes.
            let mut reply = Vec::new();
            loop {
                let mut chunk = [0u8; 4096];
                let n = stream.read(&mut chunk).await.unwrap_or_default();
                reply.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&reply).into_owned();
                let Some((head, body)) = text.split_once("\r\n\r\n") else {
                    if n == 0 { return text } else { continue }
                };
                let length = header(head, "content-length")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(0);
                if body.len() >= length || n == 0 {
                    return text;
                }
            }
        };
        let open = post(url.clone()).await;
        server.close(&token);
        let closed = post(url).await;
        assert!(
            open.starts_with("HTTP/1.1 200")
                && open.contains("\"go_to_page\"")
                && closed.starts_with("HTTP/1.1 404"),
            "{open}\n{closed}"
        );
    }
}
