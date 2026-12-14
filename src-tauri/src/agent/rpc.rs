//! JSON-RPC 2.0 over an agent's stdin and stdout, one message per line: the
//! transport of the Agent Client Protocol. Requests the agent sends to 短刀
//! (permission questions) go to a [`Handler`]; so do its notifications
//! (streamed answer text).

use serde_json::{Value, json};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex as AsyncMutex, oneshot};

pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// An error answer, either side's.
#[derive(Debug, Clone, PartialEq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl RpcError {
    pub const METHOD_NOT_FOUND: i64 = -32601;
    /// ACP's "authentication required".
    pub const AUTH_REQUIRED: i64 = -32000;

    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// What the agent asks of 短刀.
pub trait Handler: Send + Sync + 'static {
    fn request(&self, method: String, params: Value) -> BoxFuture<Result<Value, RpcError>>;
    fn notify(&self, method: &str, params: Value);
}

type Pending = Arc<Mutex<Option<HashMap<u64, oneshot::Sender<Result<Value, RpcError>>>>>>;

/// One connection to a running agent. Dropping it does not stop the agent.
pub struct Connection {
    writer: AsyncMutex<Box<dyn AsyncWrite + Send + Unpin>>,
    pending: Pending,
    next_id: AtomicU64,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Connection")
    }
}

const GONE: &str = "The AI agent stopped.";

impl Connection {
    /// Reads `input` until it ends; everything not an answer goes to `handler`.
    pub fn start(
        input: impl AsyncRead + Send + Unpin + 'static,
        output: impl AsyncWrite + Send + Unpin + 'static,
        handler: Arc<dyn Handler>,
    ) -> Arc<Self> {
        let connection = Arc::new(Self {
            writer: AsyncMutex::new(Box::new(output)),
            pending: Arc::new(Mutex::new(Some(HashMap::new()))),
            next_id: AtomicU64::new(1),
        });
        let reader = Arc::clone(&connection);
        tauri::async_runtime::spawn(async move {
            let mut lines = BufReader::new(input).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                reader.received(&line, &handler);
            }
            // The agent is gone: nothing still waiting will get an answer.
            let waiting = reader
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            for (_, sender) in waiting.into_iter().flatten() {
                let _ = sender.send(Err(RpcError::new(-32603, GONE)));
            }
        });
        connection
    }

    fn received(self: &Arc<Self>, line: &str, handler: &Arc<dyn Handler>) {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            return; // Agents may print other things; only JSON lines count.
        };
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        match (method, message.get("id").cloned()) {
            (Some(method), Some(id)) => {
                let answer = handler.request(method, params);
                let connection = Arc::clone(self);
                tauri::async_runtime::spawn(async move {
                    let reply = match answer.await {
                        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                        Err(e) => {
                            json!({"jsonrpc": "2.0", "id": id, "error": {"code": e.code, "message": e.message}})
                        }
                    };
                    let _ = connection.write(&reply).await;
                });
            }
            (Some(method), None) => handler.notify(&method, params),
            (None, Some(id)) => {
                let Some(id) = id.as_u64() else { return };
                let sender = self
                    .pending
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .as_mut()
                    .and_then(|p| p.remove(&id));
                if let Some(sender) = sender {
                    let outcome = match message.get("error") {
                        Some(error) => Err(RpcError::new(
                            error.get("code").and_then(Value::as_i64).unwrap_or(-32603),
                            error
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("The AI agent failed.")
                                .to_owned(),
                        )),
                        None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                    };
                    let _ = sender.send(outcome);
                }
            }
            (None, None) => {}
        }
    }

    async fn write(&self, message: &Value) -> Result<(), RpcError> {
        let mut line =
            serde_json::to_vec(message).map_err(|e| RpcError::new(-32603, e.to_string()))?;
        line.push(b'\n');
        let mut writer = self.writer.lock().await;
        writer
            .write_all(&line)
            .await
            .map_err(|_| RpcError::new(-32603, GONE))?;
        writer
            .flush()
            .await
            .map_err(|_| RpcError::new(-32603, GONE))
    }

    /// Sends a request and waits for its answer.
    pub async fn request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        {
            let mut pending = self
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(pending) = pending.as_mut() else {
                return Err(RpcError::new(-32603, GONE));
            };
            pending.insert(id, sender);
        }
        self.write(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await?;
        receiver
            .await
            .unwrap_or_else(|_| Err(RpcError::new(-32603, GONE)))
    }

    /// Sends a notification (no answer).
    pub async fn notify(&self, method: &str, params: Value) -> Result<(), RpcError> {
        self.write(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
            .await
    }

    /// False once the agent's output ended.
    pub fn is_open(&self) -> bool {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, duplex};

    struct Echo;
    impl Handler for Echo {
        fn request(&self, method: String, params: Value) -> BoxFuture<Result<Value, RpcError>> {
            Box::pin(async move {
                if method == "ask" {
                    Ok(json!({"echo": params}))
                } else {
                    Err(RpcError::new(RpcError::METHOD_NOT_FOUND, "no"))
                }
            })
        }
        fn notify(&self, _method: &str, _params: Value) {}
    }

    #[tokio::test]
    async fn request_should_resolve_with_the_matching_answer() {
        let (ours, theirs) = duplex(4096);
        let (our_read, our_write) = tokio::io::split(ours);
        let connection = Connection::start(our_read, our_write, Arc::new(Echo));
        let (mut their_read, mut their_write) = tokio::io::split(theirs);
        let call =
            tokio::spawn(async move { connection.request("initialize", json!({"v": 1})).await });
        let mut buffer = vec![0; 4096];
        let n = their_read.read(&mut buffer).await.unwrap_or_default();
        let sent: Value = serde_json::from_slice(&buffer[..n]).unwrap_or_default();
        assert_eq!(sent["method"], "initialize");
        let answer = json!({"jsonrpc": "2.0", "id": sent["id"], "result": {"ok": true}});
        let _ = their_write
            .write_all(format!("noise\n{answer}\n").as_bytes())
            .await;
        assert_eq!(
            call.await.ok().and_then(Result::ok),
            Some(json!({"ok": true}))
        );
    }

    #[tokio::test]
    async fn agent_requests_should_be_answered_by_the_handler() {
        let (ours, theirs) = duplex(4096);
        let (our_read, our_write) = tokio::io::split(ours);
        let _connection = Connection::start(our_read, our_write, Arc::new(Echo));
        let (mut their_read, mut their_write) = tokio::io::split(theirs);
        let _ = their_write
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"ask\",\"params\":3}\n")
            .await;
        let mut buffer = vec![0; 4096];
        let n = their_read.read(&mut buffer).await.unwrap_or_default();
        let reply: Value = serde_json::from_slice(&buffer[..n]).unwrap_or_default();
        assert_eq!(
            (reply["id"].clone(), reply["result"]["echo"].clone()),
            (json!(7), json!(3))
        );
    }

    #[tokio::test]
    async fn waiting_requests_should_fail_when_the_agent_stops() {
        let (ours, theirs) = duplex(4096);
        let (our_read, our_write) = tokio::io::split(ours);
        let connection = Connection::start(our_read, our_write, Arc::new(Echo));
        let call = {
            let c = Arc::clone(&connection);
            tokio::spawn(async move { c.request("x", Value::Null).await })
        };
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        drop(theirs);
        assert!(call.await.ok().is_some_and(|r| r.is_err()));
    }
}
