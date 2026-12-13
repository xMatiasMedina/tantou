//! Per-window document sessions (Unit of Work).
//!
//! Each window that shows a document owns one session: the file's path and
//! the current bytes, including edits that are not saved yet. Bytes are
//! shared through `Arc` so commands can work on them without holding the lock.

use crate::error::AppError;
use crate::recents::same_path;
use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

/// The password that opened a protected document. Never printed, so it can't leak into logs.
#[derive(Clone, Default)]
pub struct Password(Option<String>);

impl Password {
    pub fn as_deref(&self) -> Option<&str> {
        self.0.as_deref()
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() {
            "Password(set)"
        } else {
            "Password(none)"
        })
    }
}

/// The document one window is working on.
#[derive(Debug, Clone)]
pub struct DocumentSession {
    pub path: PathBuf,
    pub bytes: Arc<Vec<u8>>,
    /// Needed to change a password-protected file; edits keep its protection.
    pub password: Password,
}

/// All open sessions, keyed by window label.
#[derive(Debug, Default)]
pub struct Sessions {
    inner: Mutex<HashMap<String, DocumentSession>>,
}

impl Sessions {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, DocumentSession>> {
        // A poisoned lock only means another command panicked mid-update; the map itself is still usable.
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Starts (or replaces) the session for `window`.
    pub fn open(&self, window: &str, path: PathBuf, bytes: Vec<u8>) {
        let session = DocumentSession {
            path,
            bytes: Arc::new(bytes),
            password: Password::default(),
        };
        self.lock().insert(window.to_owned(), session);
    }

    /// The session for `window`.
    pub fn get(&self, window: &str) -> Result<DocumentSession, AppError> {
        self.lock().get(window).cloned().ok_or(AppError::NoDocument)
    }

    /// Replaces the working bytes (after an edit) and returns them.
    pub fn replace_bytes(&self, window: &str, bytes: Vec<u8>) -> Result<Arc<Vec<u8>>, AppError> {
        let mut map = self.lock();
        let session = map.get_mut(window).ok_or(AppError::NoDocument)?;
        session.bytes = Arc::new(bytes);
        Ok(Arc::clone(&session.bytes))
    }

    /// Remembers the password the user typed to open this window's document.
    pub fn set_password(&self, window: &str, password: String) -> Result<(), AppError> {
        let mut map = self.lock();
        let session = map.get_mut(window).ok_or(AppError::NoDocument)?;
        session.password = Password(Some(password));
        Ok(())
    }

    /// Points the session at the file it was just saved to.
    pub fn set_path(&self, window: &str, path: PathBuf) -> Result<(), AppError> {
        let mut map = self.lock();
        let session = map.get_mut(window).ok_or(AppError::NoDocument)?;
        session.path = path;
        Ok(())
    }

    /// Ends the session for `window`, freeing its bytes.
    pub fn close(&self, window: &str) {
        self.lock().remove(window);
    }

    /// Whether `window` currently shows a document.
    pub fn has_document(&self, window: &str) -> bool {
        self.lock().contains_key(window)
    }

    /// The window already showing `path`, if any.
    pub fn window_showing(&self, path: &Path) -> Option<String> {
        let wanted = path.to_string_lossy();
        self.lock()
            .iter()
            .find(|(_, s)| same_path(&s.path.to_string_lossy(), &wanted))
            .map(|(label, _)| label.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_should_fail_when_no_document_is_open() {
        let sessions = Sessions::default();
        assert!(matches!(sessions.get("main"), Err(AppError::NoDocument)));
    }

    #[test]
    fn replace_bytes_should_update_the_working_copy() {
        let sessions = Sessions::default();
        sessions.open("main", PathBuf::from("C:/a.pdf"), vec![1]);
        sessions.replace_bytes("main", vec![2, 3]).expect("replace");
        assert_eq!(*sessions.get("main").expect("session").bytes, vec![2, 3]);
    }

    #[test]
    fn window_showing_should_find_a_path_regardless_of_case() {
        let sessions = Sessions::default();
        sessions.open("doc-1", PathBuf::from("C:/Docs/A.pdf"), vec![]);
        assert_eq!(
            sessions
                .window_showing(Path::new("c:/docs/a.PDF"))
                .as_deref(),
            Some("doc-1")
        );
    }

    #[test]
    fn set_password_should_be_kept_until_another_document_opens() {
        let sessions = Sessions::default();
        sessions.open("main", PathBuf::from("C:/a.pdf"), vec![]);
        sessions
            .set_password("main", "kuro123".into())
            .expect("set");
        assert_eq!(
            sessions.get("main").expect("session").password.as_deref(),
            Some("kuro123")
        );
        sessions.open("main", PathBuf::from("C:/b.pdf"), vec![]);
        assert_eq!(
            sessions.get("main").expect("session").password.as_deref(),
            None
        );
    }

    #[test]
    fn password_debug_output_should_not_reveal_it() {
        assert_eq!(
            format!("{:?}", Password(Some("kuro123".into()))),
            "Password(set)"
        );
    }

    #[test]
    fn close_should_end_the_session() {
        let sessions = Sessions::default();
        sessions.open("main", PathBuf::from("C:/a.pdf"), vec![]);
        sessions.close("main");
        assert!(!sessions.has_document("main"));
    }
}
