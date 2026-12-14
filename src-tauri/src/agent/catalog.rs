//! The subscription providers 短刀 can run: each provider's own agent,
//! installed from npm and spoken to over the Agent Client Protocol.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A provider whose agent signs in with the user's own account.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Claude,
    Codex,
    Gemini,
    Grok,
}

impl Provider {
    pub const ALL: [Self; 4] = [Self::Claude, Self::Codex, Self::Gemini, Self::Grok];

    /// Folder name and settings key.
    pub fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Gemini => "gemini",
            Self::Grok => "grok",
        }
    }

    /// What the user sees.
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "ChatGPT",
            Self::Gemini => "Gemini",
            Self::Grok => "Grok",
        }
    }

    /// The npm package of the provider's ACP agent.
    pub fn package(self) -> &'static str {
        match self {
            Self::Claude => "@agentclientprotocol/claude-agent-acp",
            Self::Codex => "@agentclientprotocol/codex-acp",
            Self::Gemini => "@google/gemini-cli",
            Self::Grok => "@xai-official/grok",
        }
    }

    /// Arguments after the package's script that start it as an ACP agent.
    pub fn args(self) -> &'static [&'static str] {
        match self {
            Self::Claude | Self::Codex => &[],
            Self::Gemini => &["--acp"],
            Self::Grok => &["agent", "stdio"],
        }
    }

    /// The variable that moves the agent's login and settings into 短刀's own
    /// folder, apart from any copy of the same CLI the user runs themselves.
    pub fn home_var(self) -> &'static str {
        match self {
            Self::Claude => "CLAUDE_CONFIG_DIR",
            Self::Codex => "CODEX_HOME",
            Self::Gemini => "GEMINI_CLI_HOME",
            Self::Grok => "GROK_HOME",
        }
    }

    /// The package with the agent's Windows program, and the package that
    /// lists it as an optional dependency (which says the version). npm
    /// drops an optional dependency silently when its download fails, so the
    /// install checks for it and installs it by name when it is missing.
    pub fn platform_package(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Claude => Some((
                "@anthropic-ai/claude-agent-sdk",
                "@anthropic-ai/claude-agent-sdk-win32-x64",
            )),
            Self::Codex => Some(("@openai/codex", "@openai/codex-win32-x64")),
            Self::Gemini => None,
            Self::Grok => Some(("@xai-official/grok", "@xai-official/grok-win32-x64")),
        }
    }
}

/// True for a login method that signs in with an account (a subscription or
/// the provider's console), false for the API-key, cloud and gateway
/// methods: those are what the API mode of Settings is for.
pub fn is_account_login(method: &Value) -> bool {
    let id = method.get("id").and_then(Value::as_str).unwrap_or_default();
    let meta = method.get("_meta");
    let keyed = meta.is_some_and(|m| m.get("api-key").is_some() || m.get("gateway").is_some());
    !id.is_empty()
        && !keyed
        && !["api-key", "vertex", "gateway"]
            .iter()
            .any(|word| id.contains(word))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn account_logins_should_leave_out_api_key_cloud_and_gateway_methods() {
        let methods = [
            json!({"id": "claude-ai-login", "type": "terminal"}),
            json!({"id": "chat-gpt"}),
            json!({"id": "api-key", "_meta": {"api-key": {"provider": "openai"}}}),
            json!({"id": "gemini-api-key"}),
            json!({"id": "vertex-ai"}),
            json!({"id": "gateway", "_meta": {"gateway": {}}}),
            json!({"id": "grok.com"}),
        ];
        let kept: Vec<_> = methods
            .iter()
            .filter(|m| is_account_login(m))
            .map(|m| m["id"].as_str())
            .collect();
        assert_eq!(
            kept,
            [Some("claude-ai-login"), Some("chat-gpt"), Some("grok.com")]
        );
    }

    #[test]
    fn provider_should_serialize_as_its_id() {
        assert!(
            Provider::ALL
                .iter()
                .all(|p| serde_json::to_value(p).ok() == Some(json!(p.id())))
        );
    }
}
