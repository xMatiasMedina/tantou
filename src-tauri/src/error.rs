//! The error type every IPC command returns.
//!
//! `Display` strings are shown to the user verbatim, so they say what happened
//! and what to do next, in plain words.

use serde::ser::{Serialize, SerializeStruct, Serializer};
use std::io;
use std::path::{Path, PathBuf};

/// Errors surfaced to the front end as `{ kind, message }`.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("Couldn't find \"{}\". It may have been moved or deleted.", file_name(.0))]
    NotFound(PathBuf),

    #[error("Windows blocked access to \"{}\". Check that you're allowed to open it.", file_name(.0))]
    AccessDenied(PathBuf),

    #[error("Couldn't save over \"{}\". It may be open in another app or read-only. Use Save as to keep a copy.", file_name(.0))]
    SaveBlocked(PathBuf),

    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: io::Error,
    },

    #[error("{0}")]
    Engine(#[from] tantou_engine::EngineError),

    #[error("\"{}\" isn't a PDF or an image 短刀 can add.", file_name(.0))]
    UnsupportedFile(PathBuf),

    #[error("No document is open in this window.")]
    NoDocument,

    /// The AI assistant: the message already says what failed and what to do.
    #[error("{0}")]
    Ai(String),

    #[error("Something went wrong inside 短刀: {0}")]
    Internal(String),
}

/// What Tantou was doing with a file when an I/O error happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileAction {
    Open,
    Save,
}

impl FileAction {
    fn verb(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Save => "save",
        }
    }
}

impl AppError {
    /// Turns an I/O failure on `path` into the most specific variant.
    pub fn io(path: &Path, action: FileAction, source: io::Error) -> Self {
        // ERROR_SHARING_VIOLATION (32) / ERROR_LOCK_VIOLATION (33): another process holds the file.
        let locked = matches!(source.raw_os_error(), Some(32 | 33));
        let denied = locked || source.kind() == io::ErrorKind::PermissionDenied;
        if source.kind() == io::ErrorKind::NotFound {
            Self::NotFound(path.to_path_buf())
        } else if denied && action == FileAction::Save {
            Self::SaveBlocked(path.to_path_buf())
        } else if denied {
            Self::AccessDenied(path.to_path_buf())
        } else {
            Self::Io {
                context: format!("Couldn't {} \"{}\"", action.verb(), file_name(path)),
                source,
            }
        }
    }

    /// Stable identifier the front end can branch on.
    fn kind(&self) -> &'static str {
        match self {
            Self::NotFound(_) => "notFound",
            Self::AccessDenied(_) => "accessDenied",
            Self::SaveBlocked(_) => "saveBlocked",
            Self::Io { .. } => "io",
            Self::Engine(_) => "engine",
            Self::UnsupportedFile(_) => "unsupportedFile",
            Self::NoDocument => "noDocument",
            Self::Ai(_) => "ai",
            Self::Internal(_) => "internal",
        }
    }
}

impl From<tauri::Error> for AppError {
    fn from(err: tauri::Error) -> Self {
        Self::Internal(err.to_string())
    }
}

impl Serialize for AppError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("AppError", 2)?;
        state.serialize_field("kind", self.kind())?;
        state.serialize_field("message", &self.to_string())?;
        state.end()
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "C:/x/a.pdf";

    #[test]
    fn io_should_map_missing_file_to_not_found() {
        let err = AppError::io(
            Path::new(FILE),
            FileAction::Open,
            io::ErrorKind::NotFound.into(),
        );
        assert!(matches!(err, AppError::NotFound(_)));
    }

    #[test]
    fn io_should_map_sharing_violation_on_save_to_save_blocked() {
        let err = AppError::io(
            Path::new(FILE),
            FileAction::Save,
            io::Error::from_raw_os_error(32),
        );
        assert!(matches!(err, AppError::SaveBlocked(_)));
    }

    #[test]
    fn io_should_map_denied_save_to_save_blocked() {
        let err = AppError::io(
            Path::new(FILE),
            FileAction::Save,
            io::ErrorKind::PermissionDenied.into(),
        );
        assert!(matches!(err, AppError::SaveBlocked(_)));
    }

    #[test]
    fn io_should_map_denied_open_to_access_denied() {
        let err = AppError::io(
            Path::new(FILE),
            FileAction::Open,
            io::ErrorKind::PermissionDenied.into(),
        );
        assert!(matches!(err, AppError::AccessDenied(_)));
    }

    #[test]
    fn io_should_keep_other_errors_with_context() {
        let err = AppError::io(
            Path::new(FILE),
            FileAction::Open,
            io::ErrorKind::InvalidData.into(),
        );
        assert!(err.to_string().starts_with("Couldn't open \"a.pdf\""));
    }

    #[test]
    fn serialized_error_should_carry_kind_and_message() {
        let json = serde_json::to_value(AppError::NoDocument).unwrap_or_default();
        assert_eq!(json["kind"], "noDocument");
    }

    #[test]
    fn serialized_ai_error_should_carry_its_message_verbatim() {
        let json = serde_json::to_value(AppError::Ai("Stopped.".into())).unwrap_or_default();
        assert_eq!(
            (json["kind"].as_str(), json["message"].as_str()),
            (Some("ai"), Some("Stopped."))
        );
    }

    #[test]
    fn not_found_message_should_name_only_the_file() {
        let msg = AppError::NotFound(PathBuf::from("C:/secret/folder/report.pdf")).to_string();
        assert!(msg.contains("\"report.pdf\"") && !msg.contains("secret"));
    }
}
