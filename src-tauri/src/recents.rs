//! Recently opened documents (Repository pattern).
//!
//! Persisted as a small JSON file in the app data folder. Writes go to a
//! temporary file first and are renamed into place, so a crash mid-write
//! never corrupts the list.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// How many documents the hub remembers.
pub const MAX_ENTRIES: usize = 24;
const FILE_NAME: &str = "recent.json";

/// One entry in the hub's "recent" list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentDocument {
    pub path: String,
    pub name: String,
    pub folder: String,
    /// Unix time in milliseconds.
    pub opened_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_count: Option<u32>,
    /// Small first-page preview as a `data:` URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
}

/// The recent-documents list plus the file it lives in.
#[derive(Debug)]
pub struct RecentStore {
    file: PathBuf,
    items: Vec<RecentDocument>,
}

impl RecentStore {
    /// Loads the list from `dir`; a missing or unreadable file yields an empty list.
    pub fn load(dir: &Path) -> Self {
        let file = dir.join(FILE_NAME);
        let items = fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<RecentDocument>>(&bytes).ok())
            .unwrap_or_default();
        Self { file, items }
    }

    /// Entries whose file still exists, most recent first.
    ///
    /// Network paths are not probed: a disconnected share would stall the hub.
    pub fn list(&self) -> Vec<RecentDocument> {
        self.items
            .iter()
            .filter(|doc| is_network_path(&doc.path) || Path::new(&doc.path).exists())
            .cloned()
            .collect()
    }

    /// Records that `path` was just opened (moving it to the top), keeping any preview.
    pub fn touch(&mut self, path: &Path) -> io::Result<()> {
        self.touch_at(path, now_millis())
    }

    fn touch_at(&mut self, path: &Path, opened_at: u64) -> io::Result<()> {
        let key = path.to_string_lossy().into_owned();
        let previous = self.take(&key);
        let entry = RecentDocument {
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| key.clone()),
            folder: path
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            opened_at,
            page_count: previous.as_ref().and_then(|p| p.page_count),
            thumbnail: previous.and_then(|p| p.thumbnail),
            path: key,
        };
        self.items.insert(0, entry);
        self.items.truncate(MAX_ENTRIES);
        self.persist()
    }

    /// Stores the page count and preview for an entry that is already listed.
    pub fn update_details(
        &mut self,
        path: &str,
        page_count: Option<u32>,
        thumbnail: Option<String>,
    ) -> io::Result<()> {
        let Some(entry) = self.items.iter_mut().find(|d| same_path(&d.path, path)) else {
            return Ok(());
        };
        if page_count.is_some() {
            entry.page_count = page_count;
        }
        if thumbnail.is_some() {
            entry.thumbnail = thumbnail;
        }
        self.persist()
    }

    /// Forgets one document.
    pub fn remove(&mut self, path: &str) -> io::Result<()> {
        self.take(path);
        self.persist()
    }

    /// Forgets every document.
    pub fn clear(&mut self) -> io::Result<()> {
        self.items.clear();
        self.persist()
    }

    fn take(&mut self, path: &str) -> Option<RecentDocument> {
        let index = self.items.iter().position(|d| same_path(&d.path, path))?;
        Some(self.items.remove(index))
    }

    fn persist(&self) -> io::Result<()> {
        if let Some(dir) = self.file.parent() {
            fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_vec(&self.items).map_err(io::Error::other)?;
        let tmp = self.file.with_extension("json.tmp");
        fs::write(&tmp, json)?;
        fs::rename(&tmp, &self.file)
    }
}

/// Windows paths are case-insensitive; compare them that way.
pub fn same_path(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
}

fn is_network_path(path: &str) -> bool {
    path.starts_with(r"\\") || path.starts_with("//")
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, RecentStore) {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = RecentStore::load(dir.path());
        (dir, store)
    }

    fn pdf(dir: &tempfile::TempDir, name: &str) -> PathBuf {
        let path = dir.path().join(name);
        fs::write(&path, b"%PDF-1.7").expect("write fixture");
        path
    }

    #[test]
    fn touch_should_put_the_latest_document_first() {
        let (dir, mut store) = store();
        store.touch_at(&pdf(&dir, "a.pdf"), 1).expect("touch a");
        store.touch_at(&pdf(&dir, "b.pdf"), 2).expect("touch b");
        assert_eq!(store.list()[0].name, "b.pdf");
    }

    #[test]
    fn touch_should_not_duplicate_a_reopened_document() {
        let (dir, mut store) = store();
        let a = pdf(&dir, "a.pdf");
        store.touch_at(&a, 1).expect("first");
        store.touch_at(&a, 2).expect("second");
        assert_eq!(store.list().len(), 1);
    }

    #[test]
    fn touch_should_match_paths_case_insensitively() {
        let (dir, mut store) = store();
        let a = pdf(&dir, "a.pdf");
        store.touch_at(&a, 1).expect("first");
        let upper = PathBuf::from(a.to_string_lossy().to_uppercase());
        store.touch_at(&upper, 2).expect("second");
        assert_eq!(store.items.len(), 1);
    }

    #[test]
    fn touch_should_keep_the_existing_thumbnail() {
        let (dir, mut store) = store();
        let a = pdf(&dir, "a.pdf");
        store.touch_at(&a, 1).expect("touch");
        let key = a.to_string_lossy().into_owned();
        store
            .update_details(&key, Some(3), Some("data:image/webp;base64,AAA".into()))
            .expect("details");
        store.touch_at(&a, 2).expect("retouch");
        assert_eq!(
            store.list()[0].thumbnail.as_deref(),
            Some("data:image/webp;base64,AAA")
        );
    }

    #[test]
    fn list_should_hide_files_that_no_longer_exist() {
        let (dir, mut store) = store();
        let a = pdf(&dir, "a.pdf");
        store.touch_at(&a, 1).expect("touch");
        fs::remove_file(&a).expect("delete fixture");
        assert!(store.list().is_empty());
    }

    #[test]
    fn store_should_cap_the_list_length() {
        let (dir, mut store) = store();
        for i in 0..(MAX_ENTRIES + 5) {
            let at = u64::try_from(i).unwrap_or_default();
            store
                .touch_at(&pdf(&dir, &format!("{i}.pdf")), at)
                .expect("touch");
        }
        assert_eq!(store.items.len(), MAX_ENTRIES);
    }

    #[test]
    fn load_should_read_back_what_was_persisted() {
        let (dir, mut store) = store();
        store.touch_at(&pdf(&dir, "a.pdf"), 7).expect("touch");
        let reloaded = RecentStore::load(dir.path());
        assert_eq!(reloaded.list(), store.list());
    }

    #[test]
    fn load_should_tolerate_a_corrupt_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        fs::write(dir.path().join(FILE_NAME), b"{not json").expect("write");
        assert!(RecentStore::load(dir.path()).list().is_empty());
    }

    #[test]
    fn remove_should_forget_only_that_document() {
        let (dir, mut store) = store();
        let a = pdf(&dir, "a.pdf");
        store.touch_at(&a, 1).expect("a");
        store.touch_at(&pdf(&dir, "b.pdf"), 2).expect("b");
        store.remove(&a.to_string_lossy()).expect("remove");
        assert_eq!(store.list().len(), 1);
    }
}
