//! AI settings: the service address and model in `ai.json` in the app config
//! folder (Repository pattern, like `RecentStore`), and the API key in Windows
//! Credential Manager, so it is never on disk in plain text or in the webview.

use crate::error::AppError;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

const FILE_NAME: &str = "ai.json";
/// The key's Credential Manager entry (listed there as `ai-api-key.Tantou`).
const KEY_SERVICE: &str = "Tantou";
const KEY_USER: &str = "ai-api-key";

/// What `ai.json` holds. A missing field is empty: no service works for
/// everyone, so the assistant waits until the user picks one in Settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AiSettings {
    pub base_url: String,
    pub model: String,
}

impl AiSettings {
    /// True once Settings has both a service address and a model.
    pub fn is_configured(&self) -> bool {
        !self.base_url.trim().is_empty() && !self.model.trim().is_empty()
    }
}

/// The settings plus the file they live in.
#[derive(Debug)]
pub struct SettingsStore {
    file: PathBuf,
    current: Mutex<AiSettings>,
}

impl SettingsStore {
    /// Loads `ai.json` from `dir`; a missing or unreadable file yields the defaults.
    pub fn load(dir: &Path) -> Self {
        let file = dir.join(FILE_NAME);
        let current = fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<AiSettings>(&bytes).ok())
            .unwrap_or_default();
        Self {
            file,
            current: Mutex::new(current),
        }
    }

    fn lock(&self) -> MutexGuard<'_, AiSettings> {
        self.current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn get(&self) -> AiSettings {
        self.lock().clone()
    }

    /// Writes `settings` to disk, then keeps them. A temporary file renamed
    /// into place means a crash mid-write never leaves half a file.
    pub fn save(&self, settings: AiSettings) -> Result<(), AppError> {
        let mut current = self.lock();
        persist(&self.file, &settings).map_err(|source| AppError::Io {
            context: "Couldn't save the AI settings".into(),
            source,
        })?;
        *current = settings;
        Ok(())
    }
}

fn persist(file: &Path, settings: &AiSettings) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let json = serde_json::to_vec_pretty(settings).map_err(io::Error::other)?;
    let tmp = file.with_extension("json.tmp");
    fs::write(&tmp, json)?;
    fs::rename(&tmp, file)
}

/// The address typed in Settings, tidied for saving: trimmed and without a
/// trailing `/`. Fails unless it is an `http` or `https` URL with a host.
pub fn clean_base_url(raw: &str) -> Result<String, AppError> {
    let cleaned = strip(raw);
    parse_base_url(cleaned)?;
    Ok(cleaned.to_owned())
}

/// The API root that endpoint paths go under (`{base}` in `{base}/models`).
///
/// A bare host gets `/v1`, where OpenAI-compatible servers serve the API; an
/// address with a path, such as `https://generativelanguage.googleapis.com/v1beta/openai`,
/// is used as given.
pub fn api_root(base_url: &str) -> Result<Url, AppError> {
    let mut url = parse_base_url(strip(base_url))?;
    if url.path() == "/" {
        url.set_path("/v1");
    }
    Ok(url)
}

fn strip(raw: &str) -> &str {
    raw.trim().trim_end_matches('/')
}

fn parse_base_url(text: &str) -> Result<Url, AppError> {
    Url::parse(text)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
        .ok_or_else(|| {
            AppError::Ai(
                "The AI service address must be a web address that starts with http:// or https://."
                    .into(),
            )
        })
}

/// An API key: trimmed and never empty. Never printed, so it can't leak into logs.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(String);

impl ApiKey {
    /// `None` when `raw` is empty or only whitespace.
    pub fn new(raw: &str) -> Option<Self> {
        let key = raw.trim();
        (!key.is_empty()).then(|| Self(key.to_owned()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey(hidden)")
    }
}

/// Where the API key is kept. A trait so tests use memory and never touch the
/// real Credential Manager.
pub trait SecretStore: Send + Sync + fmt::Debug {
    fn get(&self) -> Result<Option<ApiKey>, AppError>;
    fn set(&self, key: &ApiKey) -> Result<(), AppError>;
    /// Removes the key; succeeds when there was none.
    fn delete(&self) -> Result<(), AppError>;
}

/// The key in Windows Credential Manager.
#[derive(Debug)]
pub struct KeyringStore;

impl KeyringStore {
    fn entry() -> Result<keyring::Entry, AppError> {
        keyring::Entry::new(KEY_SERVICE, KEY_USER).map_err(|err| credential_error("open", &err))
    }
}

impl SecretStore for KeyringStore {
    fn get(&self) -> Result<Option<ApiKey>, AppError> {
        match Self::entry()?.get_password() {
            Ok(key) => Ok(ApiKey::new(&key)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(credential_error("read", &err)),
        }
    }

    fn set(&self, key: &ApiKey) -> Result<(), AppError> {
        Self::entry()?
            .set_password(key.expose())
            .map_err(|err| credential_error("save", &err))
    }

    fn delete(&self) -> Result<(), AppError> {
        match Self::entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(credential_error("remove", &err)),
        }
    }
}

fn credential_error(action: &str, err: &keyring::Error) -> AppError {
    AppError::Ai(format!(
        "Couldn't {action} the API key in Windows Credential Manager: {err}"
    ))
}

/// The key in memory, for tests.
#[cfg(test)]
#[derive(Debug, Default)]
pub struct MemoryStore(Mutex<Option<ApiKey>>);

#[cfg(test)]
impl MemoryStore {
    pub fn with_key(key: Option<&str>) -> Self {
        Self(Mutex::new(key.and_then(ApiKey::new)))
    }

    fn lock(&self) -> MutexGuard<'_, Option<ApiKey>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(test)]
impl SecretStore for MemoryStore {
    fn get(&self) -> Result<Option<ApiKey>, AppError> {
        Ok(self.lock().clone())
    }

    fn set(&self, key: &ApiKey) -> Result<(), AppError> {
        *self.lock() = Some(key.clone());
        Ok(())
    }

    fn delete(&self) -> Result<(), AppError> {
        *self.lock() = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(base_url: &str) -> String {
        api_root(base_url)
            .map(|url| url.to_string())
            .unwrap_or_else(|err| err.to_string())
    }

    #[test]
    fn api_root_should_add_v1_to_a_bare_host() {
        assert_eq!(root("http://localhost:8080"), "http://localhost:8080/v1");
    }

    #[test]
    fn api_root_should_add_v1_after_a_lone_slash() {
        assert_eq!(root("http://localhost:8080/"), "http://localhost:8080/v1");
    }

    #[test]
    fn api_root_should_trim_spaces_and_trailing_slashes() {
        assert_eq!(
            root("  https://api.openai.com/v1//  "),
            "https://api.openai.com/v1"
        );
    }

    #[test]
    fn api_root_should_keep_a_v1_path() {
        assert_eq!(
            root("https://api.openai.com/v1"),
            "https://api.openai.com/v1"
        );
    }

    #[test]
    fn api_root_should_keep_any_other_path_as_given() {
        assert_eq!(
            root("https://generativelanguage.googleapis.com/v1beta/openai"),
            "https://generativelanguage.googleapis.com/v1beta/openai"
        );
    }

    #[test]
    fn api_root_should_reject_other_schemes() {
        assert!(api_root("ftp://example.com").is_err());
    }

    #[test]
    fn api_root_should_reject_an_address_without_a_scheme() {
        assert!(api_root("localhost:8080").is_err());
    }

    #[test]
    fn api_root_should_reject_an_empty_address() {
        assert!(api_root("   ").is_err());
    }

    #[test]
    fn clean_base_url_should_trim_and_drop_trailing_slashes() {
        assert_eq!(
            clean_base_url(" http://localhost:8080/ ").ok().as_deref(),
            Some("http://localhost:8080")
        );
    }

    #[test]
    fn clean_base_url_should_explain_a_bad_address() {
        let message = clean_base_url("localhost:8080")
            .err()
            .map(|err| err.to_string());
        assert_eq!(
            message.as_deref(),
            Some(
                "The AI service address must be a web address that starts with http:// or https://."
            )
        );
    }

    #[test]
    fn api_key_should_be_trimmed() {
        assert_eq!(
            ApiKey::new("  sk-test \r\n").map(|k| k.expose().to_owned()),
            Some("sk-test".to_owned())
        );
    }

    #[test]
    fn api_key_should_not_exist_when_blank() {
        assert_eq!(ApiKey::new(" \t "), None);
    }

    #[test]
    fn api_key_debug_output_should_not_reveal_it() {
        let key = ApiKey::new("sk-secret");
        assert_eq!(format!("{key:?}"), "Some(ApiKey(hidden))");
    }

    #[test]
    fn load_should_use_defaults_without_a_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        assert_eq!(SettingsStore::load(dir.path()).get(), AiSettings::default());
    }

    #[test]
    fn default_settings_should_not_be_configured() {
        assert!(!AiSettings::default().is_configured());
    }

    #[test]
    fn settings_should_be_configured_with_an_address_and_a_model() {
        let settings = AiSettings {
            base_url: "http://localhost:11434".into(),
            model: "llama3.2".into(),
        };
        assert!(settings.is_configured());
    }

    #[test]
    fn load_should_tolerate_a_corrupt_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        fs::write(dir.path().join(FILE_NAME), b"{not json").expect("write");
        assert_eq!(SettingsStore::load(dir.path()).get(), AiSettings::default());
    }

    #[test]
    fn load_should_default_a_missing_field() {
        let dir = tempfile::tempdir().expect("temp dir");
        fs::write(dir.path().join(FILE_NAME), br#"{"model":"gemma"}"#).expect("write");
        assert_eq!(SettingsStore::load(dir.path()).get().base_url, "");
    }

    #[test]
    fn save_should_be_read_back_by_the_next_load() {
        let dir = tempfile::tempdir().expect("temp dir");
        let saved = AiSettings {
            base_url: "https://api.openai.com/v1".into(),
            model: "gpt-test".into(),
        };
        SettingsStore::load(dir.path())
            .save(saved.clone())
            .expect("save");
        assert_eq!(SettingsStore::load(dir.path()).get(), saved);
    }

    #[test]
    fn save_should_write_camel_case_json() {
        let dir = tempfile::tempdir().expect("temp dir");
        SettingsStore::load(dir.path())
            .save(AiSettings::default())
            .expect("save");
        let json: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.path().join(FILE_NAME)).expect("read"))
                .expect("json");
        assert_eq!(json, serde_json::json!({"baseUrl": "", "model": ""}));
    }

    #[test]
    fn save_should_report_a_folder_it_cannot_create() {
        let dir = tempfile::tempdir().expect("temp dir");
        let blocker = dir.path().join("not-a-folder");
        fs::write(&blocker, b"x").expect("write");
        let store = SettingsStore::load(&blocker.join("config"));
        assert!(matches!(
            store.save(AiSettings::default()),
            Err(AppError::Io { .. })
        ));
    }
}
