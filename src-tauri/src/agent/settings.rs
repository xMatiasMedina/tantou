//! Which kind of AI the assistant uses, in `agent.json` next to `ai.json`:
//! an API service (the address and key in `ai.json`) or a subscription
//! provider's agent, and which providers 短刀 is signed in to.

use super::catalog::Provider;
use crate::error::AppError;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const FILE_NAME: &str = "agent.json";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// An OpenAI-compatible service and an API key.
    #[default]
    Api,
    /// A provider's own agent, signed in with the user's account.
    Subscription,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AgentSettings {
    pub mode: Mode,
    pub provider: Provider,
    pub signed_in: Vec<Provider>,
}

impl AgentSettings {
    pub fn is_signed_in(&self, provider: Provider) -> bool {
        self.signed_in.contains(&provider)
    }

    pub fn set_signed_in(&mut self, provider: Provider, signed_in: bool) {
        self.signed_in.retain(|p| *p != provider);
        if signed_in {
            self.signed_in.push(provider);
        }
    }
}

#[derive(Debug)]
pub struct SettingsStore {
    file: PathBuf,
    current: Mutex<AgentSettings>,
}

impl SettingsStore {
    pub fn load(dir: &Path) -> Self {
        let file = dir.join(FILE_NAME);
        let current = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            file,
            current: Mutex::new(current),
        }
    }

    pub fn get(&self) -> AgentSettings {
        self.current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Changes the settings and writes them (a temporary file renamed into place).
    pub fn update(
        &self,
        change: impl FnOnce(&mut AgentSettings),
    ) -> Result<AgentSettings, AppError> {
        let mut current = self
            .current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut next = current.clone();
        change(&mut next);
        let write = || -> std::io::Result<()> {
            if let Some(dir) = self.file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = self.file.with_extension("json.tmp");
            std::fs::write(
                &tmp,
                serde_json::to_vec_pretty(&next).map_err(std::io::Error::other)?,
            )?;
            std::fs::rename(&tmp, &self.file)
        };
        write().map_err(|source| AppError::Io {
            context: "Couldn't save the AI settings".into(),
            source,
        })?;
        *current = next.clone();
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_should_round_trip_through_the_file() {
        let dir = tempfile::tempdir().expect("temp");
        let store = SettingsStore::load(dir.path());
        let saved = store
            .update(|s| {
                s.mode = Mode::Subscription;
                s.provider = Provider::Grok;
                s.set_signed_in(Provider::Grok, true);
            })
            .expect("save");
        assert_eq!(SettingsStore::load(dir.path()).get(), saved);
    }

    #[test]
    fn a_missing_file_should_mean_api_mode() {
        let dir = tempfile::tempdir().expect("temp");
        assert_eq!(SettingsStore::load(dir.path()).get().mode, Mode::Api);
    }
}
