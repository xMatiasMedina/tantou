//! The assistant on a subscription: instead of calling an AI service with an
//! API key, 短刀 runs the provider's own agent (Claude, Codex, Gemini CLI or
//! Grok) and talks to it over the Agent Client Protocol, the way code editors
//! host these agents. The agent does the sign-in with the user's account in
//! the browser, and keeps the login in 短刀's own folder; 短刀 never sees it.
//!
//! One agent runs at a time, for every window. It starts with the first
//! question and stops after [`IDLE_STOP`] without one, so it costs nothing
//! while the assistant isn't used. Each conversation is an agent session.
//! The assistant's PDF tools reach the agent through [`tools::ToolServer`];
//! each call is run by the window whose question it answers.
//!
//! Layers: commands (here) → `install` (Node and npm), `rpc` (JSON-RPC over
//! the agent's stdio), `tools` (MCP server), `settings`, `catalog`.

mod catalog;
mod install;
mod rpc;
mod settings;
mod tools;

use crate::error::AppError;
use catalog::{Provider, is_account_login};
use install::AgentDirs;
use rpc::{BoxFuture, Connection, Handler, RpcError};
use serde::Serialize;
use serde_json::{Value, json};
use settings::{AgentSettings, Mode, SettingsStore};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::State;
use tauri::ipc::Channel;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Child;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

/// How long the agent keeps running after the last answer.
const IDLE_STOP: Duration = Duration::from_secs(5 * 60);
const START_TIMEOUT: Duration = Duration::from_secs(90);
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const TOOL_TIMEOUT: Duration = Duration::from_secs(120);
const STOPPED: &str = "Stopped.";
const NO_NODE: &str = "The subscription assistant runs the provider's own app, which needs Node.js. Install it from nodejs.org, then sign in again.";

/// What a question, a sign-in or a tool call sends the window while it runs.
#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AgentEvent {
    /// Words of the answer.
    Text { delta: String },
    /// Something the agent did on its own, such as a web search.
    Activity { text: String },
    /// A PDF tool the window should run, then answer with `agent_tool_result`.
    ToolCall {
        call_id: String,
        name: String,
        arguments: String,
    },
    /// Progress worth showing: installing, starting, waiting for the browser.
    Status { text: String },
    /// A sign-in link, in case the browser didn't open by itself.
    Url { url: String },
}

/// A way to sign in that the agent offers.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginMethod {
    pub id: String,
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SignInOutcome {
    SignedIn,
    /// More than one way to sign in: ask, then call again with the choice.
    Choose {
        methods: Vec<LoginMethod>,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderView {
    pub id: Provider,
    pub name: &'static str,
    pub installed: bool,
    pub signed_in: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentStatus {
    pub mode: Mode,
    pub provider: Provider,
    pub node_found: bool,
    pub providers: Vec<ProviderView>,
}

/// An answer in progress: where its words and tool calls go.
struct Stream {
    channel: Channel<AgentEvent>,
    text: String,
    /// Web searches under way by tool call: what each is looking for.
    searches: HashMap<String, String>,
}

/// What the agent's messages need: the answers in progress and the sign-in
/// waiting for a link.
#[derive(Default)]
struct Shared {
    streams: Mutex<HashMap<String, Stream>>,
    login: Mutex<Option<Channel<AgentEvent>>>,
    tool_waits: Mutex<HashMap<String, oneshot::Sender<Result<String, String>>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Shared {
    fn send(&self, session: &str, event: AgentEvent) {
        if let Some(stream) = lock(&self.streams).get_mut(session) {
            if let AgentEvent::Text { delta } = &event {
                stream.text.push_str(delta);
            }
            let _ = stream.channel.send(event);
        }
    }

    /// Follows one of Claude's web searches and reports it when it is done: its
    /// words arrive in pieces, and only the last update has them all.
    fn search(&self, session: &str, update: &Value) {
        let mut streams = lock(&self.streams);
        let Some(stream) = streams.get_mut(session) else {
            return;
        };
        let id = update["toolCallId"].as_str().unwrap_or_default();
        if let Some(query) = update["rawInput"]["query"].as_str() {
            stream.searches.insert(id.to_owned(), query.to_owned());
        }
        let text = match (update["status"].as_str(), stream.searches.get(id)) {
            (Some("completed"), Some(query)) => format!("Searched the web for \"{query}\""),
            (Some("failed"), Some(query)) => {
                format!("Couldn't search the web for \"{query}\"")
            }
            _ => return,
        };
        stream.searches.remove(id);
        let _ = stream.channel.send(AgentEvent::Activity { text });
    }

    /// Passes a sign-in link found in the agent's output to the window.
    fn link(&self, line: &str) {
        let Some(start) = line.find("https://") else {
            return;
        };
        let url: String = line[start..]
            .chars()
            .take_while(|c| !c.is_whitespace() && *c != '"' && *c != '\'')
            .collect();
        if let Some(channel) = lock(&self.login).as_ref() {
            let _ = channel.send(AgentEvent::Url { url });
        }
    }
}

/// Answers the agent's requests and follows its updates.
struct AgentHandler(Arc<Shared>);

impl Handler for AgentHandler {
    fn request(&self, method: String, params: Value) -> BoxFuture<Result<Value, RpcError>> {
        Box::pin(async move {
            match method.as_str() {
                "session/request_permission" => Ok(permission(&params)),
                _ => Err(RpcError::new(
                    RpcError::METHOD_NOT_FOUND,
                    format!("短刀 doesn't offer {method}"),
                )),
            }
        })
    }

    fn notify(&self, method: &str, params: Value) {
        if method != "session/update" {
            return;
        }
        let session = params["sessionId"].as_str().unwrap_or_default();
        let update = &params["update"];
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => {
                if let Some(text) = update["content"]["text"].as_str() {
                    self.0.send(
                        session,
                        AgentEvent::Text {
                            delta: text.to_owned(),
                        },
                    );
                }
            }
            Some("tool_call" | "tool_call_update") if is_search(update) => {
                self.0.search(session, update);
            }
            Some("tool_call") if !is_ours(update) => {
                if let Some(title) = update["title"].as_str().filter(|t| !t.is_empty()) {
                    self.0.send(
                        session,
                        AgentEvent::Activity {
                            text: title.to_owned(),
                        },
                    );
                }
            }
            _ => {}
        }
    }
}

/// True for Claude's own web search.
fn is_search(tool_call: &Value) -> bool {
    tool_call["_meta"]["claudeCode"]["toolName"] == "WebSearch"
}

/// True for a call of 短刀's own tools, which the window reports itself.
fn is_ours(tool_call: &Value) -> bool {
    tool_call.to_string().contains("tantou")
}

/// The answer to a permission question: 短刀's own tools may run; anything
/// else the agent wants to do on this computer (commands, file edits) may not.
fn permission(params: &Value) -> Value {
    let options = params["options"].as_array().cloned().unwrap_or_default();
    let wanted: &[&str] = if is_ours(&params["toolCall"]) {
        &["allow_once", "allow_always"]
    } else {
        &["reject_once", "reject_always"]
    };
    let choice = wanted
        .iter()
        .find_map(|kind| options.iter().find(|o| o["kind"] == *kind))
        .and_then(|o| o["optionId"].as_str());
    match choice {
        Some(id) => json!({"outcome": {"outcome": "selected", "optionId": id}}),
        None => json!({"outcome": {"outcome": "cancelled"}}),
    }
}

/// One conversation's agent session.
#[derive(Clone)]
struct Session {
    id: String,
    token: String,
    /// The agent took no system prompt: it goes before the first question.
    context_pending: bool,
}

/// The agent that is running.
struct Running {
    provider: Provider,
    connection: Arc<Connection>,
    child: Child,
    init: Value,
    sessions: HashMap<String, Session>,
    stderr: Arc<Mutex<String>>,
    busy: usize,
    last_used: Instant,
}

/// What the agent commands share.
pub struct AgentState(Arc<Inner>);

struct Inner {
    base: PathBuf,
    settings: SettingsStore,
    shared: Arc<Shared>,
    running: tokio::sync::Mutex<Option<Running>>,
    tools: tokio::sync::OnceCell<tools::ToolServer>,
    /// Answers in progress by request id: the session and connection to stop.
    requests: Mutex<HashMap<String, (String, Arc<Connection>)>>,
    sign_in: Mutex<Option<CancellationToken>>,
}

impl AgentState {
    /// Settings in `config_dir`, agents in `data_dir/agents`.
    pub fn new(config_dir: &Path, data_dir: &Path) -> Self {
        let inner = Arc::new(Inner {
            base: data_dir.join("agents"),
            settings: SettingsStore::load(config_dir),
            shared: Arc::default(),
            running: tokio::sync::Mutex::new(None),
            tools: tokio::sync::OnceCell::new(),
            requests: Mutex::default(),
            sign_in: Mutex::default(),
        });
        let idle = Arc::downgrade(&inner);
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                let Some(inner) = idle.upgrade() else { return };
                let mut running = inner.running.lock().await;
                if running
                    .as_ref()
                    .is_some_and(|r| r.busy == 0 && r.last_used.elapsed() >= IDLE_STOP)
                {
                    inner.stop(&mut running).await;
                }
            }
        });
        Self(inner)
    }
}

fn agent_error(provider: Provider, e: &RpcError) -> AppError {
    if e.code == RpcError::AUTH_REQUIRED {
        return AppError::Ai(format!("Sign in to {} again in Settings.", provider.name()));
    }
    AppError::Ai(format!(
        "{} couldn't answer: {}",
        provider.name(),
        e.message
    ))
}

/// The last lines the agent wrote to stderr, for a start that failed.
fn tail(text: &str) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(3)..].join(" ")
}

/// Reads an agent's stderr: the last few KB for error messages, and any
/// sign-in link while a sign-in waits for one.
fn drain(
    output: impl AsyncRead + Send + Unpin + 'static,
    keep: Arc<Mutex<String>>,
    shared: Arc<Shared>,
) {
    tauri::async_runtime::spawn(async move {
        let mut lines = BufReader::new(output).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            shared.link(&line);
            let mut kept = lock(&keep);
            kept.push_str(&line);
            kept.push('\n');
            if kept.len() > 8192 {
                let cut = kept.len() - 4096;
                let cut = (cut..kept.len())
                    .find(|i| kept.is_char_boundary(*i))
                    .unwrap_or(0);
                kept.drain(..cut);
            }
        }
    });
}

impl Inner {
    fn dirs(&self, provider: Provider) -> AgentDirs {
        AgentDirs::new(&self.base, provider)
    }

    async fn tool_server(&self) -> Result<&tools::ToolServer, AppError> {
        self.tools
            .get_or_try_init(tools::ToolServer::start)
            .await
            .map_err(|source| AppError::Io {
                context: "Couldn't offer the PDF tools to the AI agent".into(),
                source,
            })
    }

    async fn stop(&self, running: &mut Option<Running>) {
        if let Some(mut agent) = running.take() {
            if let Some(server) = self.tools.get() {
                for session in agent.sessions.values() {
                    server.close(&session.token);
                }
            }
            let _ = agent.child.start_kill();
            let _ = agent.child.wait().await;
        }
    }

    /// The provider's agent, running and initialized.
    async fn ensure<'a>(
        &self,
        running: &'a mut Option<Running>,
        provider: Provider,
    ) -> Result<&'a mut Running, AppError> {
        let alive = running.as_mut().is_some_and(|r| {
            r.provider == provider
                && r.connection.is_open()
                && r.child.try_wait().ok().flatten().is_none()
        });
        if !alive {
            self.stop(running).await;
            *running = Some(self.spawn(provider).await?);
        }
        running
            .as_mut()
            .ok_or_else(|| AppError::Internal("the agent didn't start".into()))
    }

    async fn spawn(&self, provider: Provider) -> Result<Running, AppError> {
        let node = install::find_node().ok_or_else(|| AppError::Ai(NO_NODE.into()))?;
        let dirs = self.dirs(provider);
        let entry = install::entry(&dirs, provider)
            .filter(|_| install::is_installed(&dirs, provider))
            .ok_or_else(|| {
                AppError::Ai(format!("Sign in to {} in Settings first.", provider.name()))
            })?;
        for dir in [&dirs.home, &dirs.work] {
            std::fs::create_dir_all(dir).map_err(|source| AppError::Io {
                context: "Couldn't prepare the AI agent's folder".into(),
                source,
            })?;
        }
        let mut child = install::hidden(&node)
            .arg(&entry)
            .args(provider.args())
            .env(provider.home_var(), &dirs.home)
            .current_dir(&dirs.work)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|source| AppError::Io {
                context: format!("Couldn't start the {} agent", provider.name()),
                source,
            })?;
        install::tie_to_app(&child);
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(AppError::Internal("the agent has no pipes".into()));
        };
        let errors = Arc::new(Mutex::new(String::new()));
        drain(stderr, Arc::clone(&errors), Arc::clone(&self.shared));
        let connection = Connection::start(
            stdout,
            stdin,
            Arc::new(AgentHandler(Arc::clone(&self.shared))),
        );
        let hello = json!({
            "protocolVersion": 1,
            "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false, "auth": {"terminal": true}},
            "clientInfo": {"name": "tantou", "title": "短刀", "version": env!("CARGO_PKG_VERSION")},
        });
        let init = match tokio::time::timeout(
            START_TIMEOUT,
            connection.request("initialize", hello),
        )
        .await
        {
            Ok(Ok(init)) => init,
            Ok(Err(e)) => {
                let detail = tail(&lock(&errors));
                return Err(AppError::Ai(format!(
                    "The {} agent didn't start: {}",
                    provider.name(),
                    if detail.is_empty() { e.message } else { detail }
                )));
            }
            Err(_) => {
                return Err(AppError::Ai(format!(
                    "The {} agent took too long to start.",
                    provider.name()
                )));
            }
        };
        Ok(Running {
            provider,
            connection,
            child,
            init,
            sessions: HashMap::new(),
            stderr: errors,
            busy: 0,
            last_used: Instant::now(),
        })
    }

    /// A new agent session for a conversation, with 短刀's tools and instructions.
    async fn open_session(
        &self,
        agent: &Running,
        context: &str,
        tool_defs: &[Value],
    ) -> Result<Session, AppError> {
        let server = self.tool_server().await?;
        let session_id: Arc<OnceLock<String>> = Arc::default();
        let runner = self.tool_runner(Arc::clone(&session_id));
        let (url, token) = server.open(tool_defs, runner);
        let dirs = self.dirs(agent.provider);
        let capabilities = &agent.init["agentCapabilities"];
        let mut params = json!({"cwd": dirs.work, "mcpServers": []});
        if capabilities["mcpCapabilities"]["http"].as_bool() == Some(true) {
            params["mcpServers"] =
                json!([{"type": "http", "name": "tantou", "url": url, "headers": []}]);
        }
        if agent.provider == Provider::Claude {
            // No coding tools and none of the user's own Claude Code settings: only
            // the PDF tools and Claude's web search, which may run without asking.
            params["_meta"] = json!({"claudeCode": {"options": {"tools": ["WebSearch"], "settingSources": [], "allowedTools": ["mcp__tantou", "WebSearch"]}}});
        }
        let prompt_modes = &capabilities["sessionCapabilities"]["systemPrompt"];
        let mut context_pending = true;
        if prompt_modes.is_object() {
            let mode = if prompt_modes["mode"]["override"].is_object() {
                "override"
            } else {
                "append"
            };
            let mut with_prompt = params.clone();
            with_prompt["systemPrompt"] =
                json!({"mode": mode, "content": [{"type": "text", "text": context}]});
            match agent.connection.request("session/new", with_prompt).await {
                Ok(reply) => {
                    context_pending = false;
                    return self.opened(reply, &session_id, token, context_pending, agent.provider);
                }
                Err(e) if e.code == RpcError::AUTH_REQUIRED => {
                    return Err(self.signed_out(agent.provider, &e));
                }
                Err(_) => {} // Try once more, with the instructions in the first question.
            }
        }
        match agent.connection.request("session/new", params).await {
            Ok(reply) => self.opened(reply, &session_id, token, context_pending, agent.provider),
            Err(e) => {
                server.close(&token);
                Err(if e.code == RpcError::AUTH_REQUIRED {
                    self.signed_out(agent.provider, &e)
                } else {
                    agent_error(agent.provider, &e)
                })
            }
        }
    }

    fn opened(
        &self,
        reply: Value,
        cell: &OnceLock<String>,
        token: String,
        context_pending: bool,
        provider: Provider,
    ) -> Result<Session, AppError> {
        let id = reply["sessionId"]
            .as_str()
            .ok_or_else(|| {
                AppError::Ai(format!("{} didn't start a conversation.", provider.name()))
            })?
            .to_owned();
        let _ = cell.set(id.clone());
        Ok(Session {
            id,
            token,
            context_pending,
        })
    }

    fn signed_out(&self, provider: Provider, e: &RpcError) -> AppError {
        let _ = self.settings.update(|s| s.set_signed_in(provider, false));
        agent_error(provider, e)
    }

    /// Runs a tool call of one session in the window whose question it answers.
    fn tool_runner(&self, session: Arc<OnceLock<String>>) -> tools::Runner {
        let shared = Arc::clone(&self.shared);
        Arc::new(move |name, arguments| {
            let shared = Arc::clone(&shared);
            let session = Arc::clone(&session);
            Box::pin(async move {
                let session = session
                    .get()
                    .ok_or("The conversation isn't ready yet.")?
                    .clone();
                static NEXT_CALL: std::sync::atomic::AtomicU64 =
                    std::sync::atomic::AtomicU64::new(1);
                let call_id = format!(
                    "call-{}",
                    NEXT_CALL.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                );
                let (sender, receiver) = oneshot::channel();
                lock(&shared.tool_waits).insert(call_id.clone(), sender);
                let sent = {
                    let streams = lock(&shared.streams);
                    streams.get(&session).map(|s| {
                        s.channel
                            .send(AgentEvent::ToolCall {
                                call_id: call_id.clone(),
                                name,
                                arguments: arguments.to_string(),
                            })
                            .is_ok()
                    })
                };
                if sent != Some(true) {
                    lock(&shared.tool_waits).remove(&call_id);
                    return Err("短刀 isn't waiting for an answer in this conversation.".to_owned());
                }
                let outcome = tokio::time::timeout(TOOL_TIMEOUT, receiver).await;
                lock(&shared.tool_waits).remove(&call_id);
                match outcome {
                    Ok(Ok(result)) => result,
                    _ => Err("The tool didn't finish.".to_owned()),
                }
            })
        })
    }

    async fn prompt(
        &self,
        request_id: &str,
        conversation: &str,
        context: &str,
        question: &str,
        tool_defs: &[Value],
        channel: Channel<AgentEvent>,
    ) -> Result<String, AppError> {
        let settings = self.settings.get();
        let provider = settings.provider;
        let (connection, session) = {
            let mut running = self.running.lock().await;
            if running
                .as_ref()
                .is_none_or(|r| r.provider != provider || !r.connection.is_open())
            {
                let _ = channel.send(AgentEvent::Status {
                    text: format!("Starting {}…", provider.name()),
                });
            }
            let agent = self.ensure(&mut running, provider).await?;
            agent.busy += 1;
            agent.last_used = Instant::now();
            let session = match agent.sessions.get(conversation) {
                Some(session) => Ok(session.clone()),
                None => match self.open_session(agent, context, tool_defs).await {
                    Ok(session) => {
                        agent
                            .sessions
                            .insert(conversation.to_owned(), session.clone());
                        Ok(session)
                    }
                    Err(e) => Err(e),
                },
            };
            let session = match session {
                Ok(session) => session,
                Err(e) => {
                    agent.busy -= 1;
                    return Err(e);
                }
            };
            if let Some(kept) = agent.sessions.get_mut(conversation) {
                kept.context_pending = false;
            }
            (Arc::clone(&agent.connection), session)
        };
        lock(&self.shared.streams).insert(
            session.id.clone(),
            Stream {
                channel,
                text: String::new(),
                searches: HashMap::new(),
            },
        );
        lock(&self.requests).insert(
            request_id.to_owned(),
            (session.id.clone(), Arc::clone(&connection)),
        );
        let text = if session.context_pending {
            format!("{context}\n\n---\n\n{question}")
        } else {
            question.to_owned()
        };
        let outcome = connection
            .request(
                "session/prompt",
                json!({"sessionId": session.id, "prompt": [{"type": "text", "text": text}]}),
            )
            .await;
        let answer = lock(&self.shared.streams)
            .remove(&session.id)
            .map(|s| s.text)
            .unwrap_or_default();
        let stopped = lock(&self.requests).remove(request_id).is_none();
        {
            let mut running = self.running.lock().await;
            if let Some(agent) = running.as_mut().filter(|a| a.provider == provider) {
                agent.busy = agent.busy.saturating_sub(1);
                agent.last_used = Instant::now();
                if !agent.connection.is_open() {
                    let detail = tail(&lock(&agent.stderr));
                    if !detail.is_empty() && outcome.is_err() {
                        return Err(AppError::Ai(format!(
                            "The {} agent stopped: {detail}",
                            provider.name()
                        )));
                    }
                }
            }
        }
        match outcome {
            Ok(reply) if reply["stopReason"] == "cancelled" || stopped => {
                Err(AppError::Ai(STOPPED.into()))
            }
            Ok(reply) if reply["stopReason"] == "refusal" => Err(AppError::Ai(format!(
                "{} declined to answer.",
                provider.name()
            ))),
            Ok(_) => Ok(answer),
            Err(e) if e.code == RpcError::AUTH_REQUIRED => Err(self.signed_out(provider, &e)),
            Err(e) => Err(agent_error(provider, &e)),
        }
    }

    async fn cancel(&self, request_id: &str) {
        let entry = lock(&self.requests).remove(request_id);
        if let Some((session, connection)) = entry {
            let _ = connection
                .notify("session/cancel", json!({"sessionId": session}))
                .await;
        }
    }

    async fn end_conversation(&self, conversation: &str) {
        let mut running = self.running.lock().await;
        let Some(agent) = running.as_mut() else {
            return;
        };
        let Some(session) = agent.sessions.remove(conversation) else {
            return;
        };
        if let Some(server) = self.tools.get() {
            server.close(&session.token);
        }
        if agent.init["agentCapabilities"]["sessionCapabilities"]["close"].is_object() {
            let connection = Arc::clone(&agent.connection);
            tauri::async_runtime::spawn(async move {
                let _ = connection
                    .request("session/close", json!({"sessionId": session.id}))
                    .await;
            });
        }
    }

    fn status(&self) -> AgentStatus {
        let settings: AgentSettings = self.settings.get();
        AgentStatus {
            mode: settings.mode,
            provider: settings.provider,
            node_found: install::find_node().is_some(),
            providers: Provider::ALL
                .iter()
                .map(|&p| ProviderView {
                    id: p,
                    name: p.name(),
                    installed: install::is_installed(&self.dirs(p), p),
                    signed_in: settings.is_signed_in(p),
                })
                .collect(),
        }
    }

    async fn sign_in(
        &self,
        provider: Provider,
        method: Option<String>,
        channel: Channel<AgentEvent>,
    ) -> Result<SignInOutcome, AppError> {
        let node = install::find_node().ok_or_else(|| AppError::Ai(NO_NODE.into()))?;
        let dirs = self.dirs(provider);
        let token = CancellationToken::new();
        *lock(&self.sign_in) = Some(token.clone());
        let work = async {
            if !install::is_installed(&dirs, provider) {
                let _ = channel.send(AgentEvent::Status {
                    text: format!(
                        "Installing the {} app. The first time takes a few minutes…",
                        provider.name()
                    ),
                });
                install::install(&node, &dirs, provider).await?;
            }
            let _ = channel.send(AgentEvent::Status {
                text: format!("Starting {}…", provider.name()),
            });
            let (connection, methods) = {
                let mut running = self.running.lock().await;
                let agent = self.ensure(&mut running, provider).await?;
                let methods: Vec<Value> = agent.init["authMethods"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(is_account_login)
                    .collect();
                (Arc::clone(&agent.connection), methods)
            };
            if methods.is_empty() {
                return Err(AppError::Ai(format!(
                    "{} offers no way to sign in with an account.",
                    provider.name()
                )));
            }
            let chosen = match method {
                Some(id) => methods.iter().find(|m| m["id"] == id.as_str()).cloned(),
                None if methods.len() == 1 => methods.first().cloned(),
                None => {
                    let methods = methods
                        .iter()
                        .map(|m| LoginMethod {
                            id: m["id"].as_str().unwrap_or_default().to_owned(),
                            name: m["name"].as_str().unwrap_or_default().to_owned(),
                            description: m["description"]
                                .as_str()
                                .unwrap_or_default()
                                .trim()
                                .to_owned(),
                        })
                        .collect();
                    return Ok(SignInOutcome::Choose { methods });
                }
            };
            let chosen = chosen.ok_or_else(|| {
                AppError::Ai("That way of signing in isn't offered any more.".into())
            })?;
            let _ = channel.send(AgentEvent::Status {
                text: "Finish signing in in your browser…".into(),
            });
            *lock(&self.shared.login) = Some(channel.clone());
            let signed =
                if chosen["type"] == "terminal" || chosen["_meta"]["terminal-auth"].is_object() {
                    let args: Vec<String> = chosen["args"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|v| v.as_str().map(str::to_owned))
                                .collect()
                        })
                        .unwrap_or_default();
                    self.terminal_login(&node, &dirs, provider, &args).await
                } else {
                    connection
                        .request("authenticate", json!({"methodId": chosen["id"]}))
                        .await
                        .map(|_| ())
                        .map_err(|e| {
                            AppError::Ai(format!(
                                "Signing in to {} failed: {}",
                                provider.name(),
                                e.message
                            ))
                        })
                };
            *lock(&self.shared.login) = None;
            signed?;
            // A fresh agent reads the new login.
            self.stop(&mut *self.running.lock().await).await;
            self.settings.update(|s| s.set_signed_in(provider, true))?;
            Ok(SignInOutcome::SignedIn)
        };
        let outcome = tokio::select! {
            outcome = tokio::time::timeout(SIGN_IN_TIMEOUT, work) => outcome.unwrap_or_else(|_| Err(AppError::Ai("Signing in took too long. Try again.".into()))),
            () = token.cancelled() => Err(AppError::Ai(STOPPED.into())),
        };
        *lock(&self.shared.login) = None;
        *lock(&self.sign_in) = None;
        outcome
    }

    /// A login the agent runs as its own command (Claude's `auth login`).
    async fn terminal_login(
        &self,
        node: &Path,
        dirs: &AgentDirs,
        provider: Provider,
        args: &[String],
    ) -> Result<(), AppError> {
        let entry = install::entry(dirs, provider).ok_or_else(|| {
            AppError::Ai(format!("Sign in to {} in Settings first.", provider.name()))
        })?;
        let mut child = install::hidden(node)
            .arg(entry)
            .args(args)
            .env(provider.home_var(), &dirs.home)
            .current_dir(&dirs.work)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|source| AppError::Io {
                context: format!("Couldn't start the {} sign-in", provider.name()),
                source,
            })?;
        install::tie_to_app(&child);
        let output = Arc::new(Mutex::new(String::new()));
        if let Some(out) = child.stdout.take() {
            drain(out, Arc::clone(&output), Arc::clone(&self.shared));
        }
        if let Some(err) = child.stderr.take() {
            drain(err, Arc::clone(&output), Arc::clone(&self.shared));
        }
        let status = child.wait().await.map_err(|source| AppError::Io {
            context: format!("The {} sign-in failed", provider.name()),
            source,
        })?;
        if status.success() {
            Ok(())
        } else {
            Err(AppError::Ai(format!(
                "Signing in to {} didn't finish. {}",
                provider.name(),
                tail(&lock(&output))
            )))
        }
    }

    async fn sign_out(&self, provider: Provider) -> Result<(), AppError> {
        {
            let mut running = self.running.lock().await;
            if running.as_ref().is_some_and(|r| r.provider == provider) {
                self.stop(&mut running).await;
            }
        }
        let home = self.dirs(provider).home;
        if home.exists() {
            std::fs::remove_dir_all(&home).map_err(|source| AppError::Io {
                context: format!("Couldn't remove the {} login", provider.name()),
                source,
            })?;
        }
        self.settings.update(|s| s.set_signed_in(provider, false))?;
        Ok(())
    }
}

/// Subscription mode, the chosen provider and where each provider stands.
#[tauri::command]
pub async fn agent_get_status(state: State<'_, AgentState>) -> Result<AgentStatus, AppError> {
    Ok(state.0.status())
}

/// Saves API or subscription mode and the provider.
#[tauri::command]
pub async fn agent_save_settings(
    state: State<'_, AgentState>,
    mode: Mode,
    provider: Provider,
) -> Result<AgentStatus, AppError> {
    state.0.settings.update(|s| {
        s.mode = mode;
        s.provider = provider;
    })?;
    Ok(state.0.status())
}

/// Installs the provider's agent if needed and runs its sign-in in the
/// browser. With several ways to sign in and no `method`, returns them.
#[tauri::command]
pub async fn agent_sign_in(
    state: State<'_, AgentState>,
    provider: Provider,
    method: Option<String>,
    on_event: Channel<AgentEvent>,
) -> Result<SignInOutcome, AppError> {
    state.0.sign_in(provider, method, on_event).await
}

#[tauri::command]
pub fn agent_cancel_sign_in(state: State<'_, AgentState>) {
    if let Some(token) = lock(&state.0.sign_in).as_ref() {
        token.cancel();
    }
}

/// Forgets the provider's login: removes 短刀's copy of it.
#[tauri::command]
pub async fn agent_sign_out(
    state: State<'_, AgentState>,
    provider: Provider,
) -> Result<AgentStatus, AppError> {
    state.0.sign_out(provider).await?;
    Ok(state.0.status())
}

/// Asks the agent `question` in `conversation` and returns the answer.
/// `context` (instructions and the document) is used when the conversation
/// starts a new agent session. Words and tool calls arrive on `on_event`.
#[tauri::command]
pub async fn agent_prompt(
    state: State<'_, AgentState>,
    request_id: String,
    conversation: String,
    context: String,
    question: String,
    tools: Vec<Value>,
    on_event: Channel<AgentEvent>,
) -> Result<String, AppError> {
    state
        .0
        .prompt(
            &request_id,
            &conversation,
            &context,
            &question,
            &tools,
            on_event,
        )
        .await
}

#[tauri::command]
pub async fn agent_cancel(
    state: State<'_, AgentState>,
    request_id: String,
) -> Result<(), AppError> {
    state.0.cancel(&request_id).await;
    Ok(())
}

/// The result of a tool the window ran for the agent.
#[tauri::command]
pub fn agent_tool_result(state: State<'_, AgentState>, call_id: String, ok: bool, text: String) {
    if let Some(sender) = lock(&state.0.shared.tool_waits).remove(&call_id) {
        let _ = sender.send(if ok { Ok(text) } else { Err(text) });
    }
}

/// Ends a conversation's agent session (the window started over or closed).
#[tauri::command]
pub async fn agent_end_conversation(
    state: State<'_, AgentState>,
    conversation: String,
) -> Result<(), AppError> {
    state.0.end_conversation(&conversation).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_should_allow_tantou_tools_and_refuse_everything_else() {
        let options = json!([
            {"optionId": "a", "kind": "allow_once"},
            {"optionId": "r", "kind": "reject_once"},
        ]);
        let ours = permission(
            &json!({"toolCall": {"title": "mcp__tantou__fill_form_field"}, "options": options}),
        );
        let theirs = permission(&json!({"toolCall": {"title": "Run rm -rf"}, "options": options}));
        assert_eq!(
            (
                ours["outcome"]["optionId"].clone(),
                theirs["outcome"]["optionId"].clone()
            ),
            (json!("a"), json!("r"))
        );
    }

    #[test]
    fn tail_should_keep_the_last_three_lines() {
        assert_eq!(tail("a\n\nb\nc\nd\n"), "b c d");
    }
}
