//! AI assistant backend: settings, the API key, and calls to an
//! OpenAI-compatible chat API.
//!
//! The webview can't call the AI service itself (services rarely allow
//! cross-origin requests) and the API key must stay out of JavaScript, so the
//! front end hands the conversation to these commands. Answers stream back
//! over a channel while the request runs; the front end runs the tools the
//! model asks for and sends their results in the next `ai_chat`.
//!
//! Layers: commands (here) → `settings` (file and key store) and `client`
//! (HTTP) → `stream` (answer assembly) and `protocol` (IPC and wire formats);
//! `requests` tracks what `ai_cancel` can stop.

mod client;
mod protocol;
mod requests;
mod settings;
mod stream;
#[cfg(test)]
mod tests;

use crate::error::AppError;
use client::{AiClient, ClientOptions, Endpoint};
use protocol::{AiEvent, AiModel, AiReply, AiSettingsView, ChatMessage, ChatRequest, ToolDef};
use requests::Requests;
use settings::{AiSettings, ApiKey, KeyringStore, SecretStore, SettingsStore};
use std::path::Path;
use tauri::State;
use tauri::ipc::Channel;

/// What a stopped `ai_chat` fails with.
const STOPPED: &str = "Stopped.";
const NOT_SET_UP: &str = "Connect an AI service in Settings first.";

/// What the AI commands share: settings, the key store, the HTTP client and
/// the requests that can still be stopped.
#[derive(Debug)]
pub struct AiState {
    settings: SettingsStore,
    secrets: Box<dyn SecretStore>,
    /// Built once at startup; if that failed, each AI command reports why
    /// instead of the whole app refusing to start.
    client: Result<AiClient, String>,
    requests: Requests,
}

impl AiState {
    /// Settings in `config_dir`, the key in Windows Credential Manager.
    pub fn new(config_dir: &Path) -> Self {
        Self::with_parts(
            config_dir,
            Box::new(KeyringStore),
            &ClientOptions::default(),
        )
    }

    fn with_parts(
        config_dir: &Path,
        secrets: Box<dyn SecretStore>,
        options: &ClientOptions,
    ) -> Self {
        Self {
            settings: SettingsStore::load(config_dir),
            secrets,
            client: AiClient::new(options).map_err(|err| {
                format!("短刀 couldn't prepare its connection to AI services: {err}")
            }),
            requests: Requests::default(),
        }
    }

    fn client(&self) -> Result<&AiClient, AppError> {
        self.client
            .as_ref()
            .map_err(|reason| AppError::Ai(reason.clone()))
    }

    fn settings_view(&self) -> Result<AiSettingsView, AppError> {
        let AiSettings { base_url, model } = self.settings.get();
        Ok(AiSettingsView {
            base_url,
            model,
            has_key: self.secrets.get()?.is_some(),
        })
    }

    fn save_settings(
        &self,
        base_url: &str,
        model: &str,
        api_key: Option<&str>,
    ) -> Result<AiSettingsView, AppError> {
        let settings = AiSettings {
            base_url: settings::clean_base_url(base_url)?,
            model: model.trim().to_owned(),
        };
        match api_key.map(ApiKey::new) {
            None => {}
            Some(Some(key)) => self.secrets.set(&key)?,
            Some(None) => self.secrets.delete()?,
        }
        self.settings.save(settings)?;
        self.settings_view()
    }

    async fn list_models(
        &self,
        base_url: &str,
        api_key: Option<&str>,
    ) -> Result<Vec<AiModel>, AppError> {
        let key = match api_key {
            None => self.secrets.get()?,
            Some(raw) => ApiKey::new(raw),
        };
        let endpoint = Endpoint::new(base_url, key)?;
        self.client()?.list_models(&endpoint).await
    }

    async fn chat(
        &self,
        request_id: &str,
        messages: &[ChatMessage],
        tools: &[ToolDef],
        emit: impl FnMut(AiEvent) + Send,
    ) -> Result<AiReply, AppError> {
        let running = self.requests.start(request_id)?;
        let work = async {
            let settings = self.settings.get();
            if !settings.is_configured() {
                return Err(AppError::Ai(NOT_SET_UP.into()));
            }
            let endpoint = Endpoint::new(&settings.base_url, self.secrets.get()?)?;
            let body = ChatRequest::new(&settings.model, messages, tools);
            self.client()?.chat(&endpoint, &body, emit).await
        };
        // Stopping drops the request mid-flight, which closes the connection:
        // the service sees the client leave and stops generating.
        running
            .token()
            .run_until_cancelled(work)
            .await
            .unwrap_or_else(|| Err(AppError::Ai(STOPPED.into())))
    }

    fn cancel(&self, request_id: &str) {
        self.requests.cancel(request_id);
    }
}

// The settings commands are async so Credential Manager and file access run
// off the UI thread.

/// The saved address and model, and whether an API key is stored.
#[tauri::command]
pub async fn ai_get_settings(state: State<'_, AiState>) -> Result<AiSettingsView, AppError> {
    state.settings_view()
}

/// Saves the address and model. `api_key`: `None` keeps the stored key, an
/// empty string deletes it, anything else replaces it (trimmed).
#[tauri::command]
pub async fn ai_save_settings(
    state: State<'_, AiState>,
    base_url: String,
    model: String,
    api_key: Option<String>,
) -> Result<AiSettingsView, AppError> {
    state.save_settings(&base_url, &model, api_key.as_deref())
}

/// The models a service offers, for "Test connection" before saving.
/// `api_key`: `None` uses the stored key, an empty string sends none,
/// anything else is sent instead of the stored one.
#[tauri::command]
pub async fn ai_list_models(
    state: State<'_, AiState>,
    base_url: String,
    api_key: Option<String>,
) -> Result<Vec<AiModel>, AppError> {
    state.list_models(&base_url, api_key.as_deref()).await
}

/// Sends the conversation using the saved settings and returns the answer.
/// Text, reasoning and tool-call names reach `on_event` as they arrive;
/// `ai_cancel(request_id)` makes this fail promptly with "Stopped.".
#[tauri::command]
pub async fn ai_chat(
    state: State<'_, AiState>,
    request_id: String,
    messages: Vec<ChatMessage>,
    tools: Vec<ToolDef>,
    on_event: Channel<AiEvent>,
) -> Result<AiReply, AppError> {
    let emit = |event: AiEvent| {
        // A window that closed can't take events; the reply is returned anyway.
        let _ = on_event.send(event);
    };
    state.chat(&request_id, &messages, &tools, emit).await
}

/// Stops the `ai_chat` with this id. Unknown ids are ignored.
#[tauri::command]
pub fn ai_cancel(state: State<'_, AiState>, request_id: String) {
    state.cancel(&request_id);
}
