//! IPC commands: a thin facade over sessions, recent documents, the PDF
//! engine and the OS. Heavy work (file I/O, PDF rewriting) runs on the
//! blocking pool so the UI thread never waits on disk.

use crate::error::{AppError, FileAction};
use crate::platform;
use crate::recents::{RecentDocument, RecentStore};
use crate::session::Sessions;
use crate::window_manager::PendingOpens;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use tantou_engine::{AppendSource, EditOp, InsertAt};
use tauri::ipc::{InvokeBody, Request, Response};
use tauri::{State, WebviewWindow};

/// The recent-documents repository, shared by all windows.
#[derive(Debug)]
pub struct Recents(Mutex<RecentStore>);

impl Recents {
    pub fn new(store: RecentStore) -> Self {
        Self(Mutex::new(store))
    }

    fn lock(&self) -> MutexGuard<'_, RecentStore> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// What the front end needs to know about an opened or saved document.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentInfo {
    path: String,
    name: String,
    size: u64,
}

impl DocumentInfo {
    fn new(path: &Path, size: usize) -> Self {
        Self {
            path: path.to_string_lossy().into_owned(),
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            size: u64::try_from(size).unwrap_or(u64::MAX),
        }
    }
}

/// OS facts the UI adapts to.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemInfo {
    /// Windows accent palette, lightest to darkest, as `#rrggbb`.
    accent_palette: Option<Vec<String>>,
    /// The window's glass tint, which follows the Start menu's accent.
    glass: crate::glass::GlassColors,
    is_default_pdf_app: bool,
    version: &'static str,
}

/// Runs `job` on the blocking pool. A panic (say, the PDF parser tripping over
/// a malformed file) comes back as an error; the window and its document stay.
async fn blocking<T, F>(job: F) -> Result<T, AppError>
where
    F: FnOnce() -> Result<T, AppError> + Send + 'static,
    T: Send + 'static,
{
    tauri::async_runtime::spawn_blocking(job)
        .await
        .map_err(|err| match err {
            tauri::Error::JoinError(join) if join.is_panic() => AppError::Internal(
                "this PDF has a structure 短刀 can't change. Your file wasn't modified.".into(),
            ),
            other => AppError::Internal(other.to_string()),
        })?
}

fn resolve(path: &str) -> Result<PathBuf, AppError> {
    let raw = PathBuf::from(path);
    dunce::canonicalize(&raw).map_err(|err| AppError::io(&raw, FileAction::Open, err))
}

fn read_file(path: &Path) -> Result<Vec<u8>, AppError> {
    fs::read(path).map_err(|err| AppError::io(path, FileAction::Open, err))
}

/// Writes next to the target, then renames over it, so a failed save never leaves a half-written PDF.
fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), AppError> {
    let mut temp_name = path.file_name().unwrap_or_default().to_os_string();
    temp_name.push(".tantou-saving");
    let temp = path.with_file_name(temp_name);
    let attempt = (|| -> io::Result<()> {
        let mut file = fs::File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    attempt.map_err(|err| {
        let _ = fs::remove_file(&temp);
        AppError::io(path, FileAction::Save, err)
    })
}

/// Classifies a file picked for "Add pages" by its leading bytes.
fn append_source(path: &Path, bytes: Vec<u8>) -> Result<AppendSource, AppError> {
    let head = &bytes[..bytes.len().min(1024)];
    if head.windows(5).any(|w| w == b"%PDF-") {
        Ok(AppendSource::Pdf(bytes))
    } else if bytes.starts_with(b"\x89PNG") || bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Ok(AppendSource::Image(bytes))
    } else {
        Err(AppError::UnsupportedFile(path.to_path_buf()))
    }
}

/// The files queued for this window: the first to open, the rest as tabs.
#[tauri::command]
pub fn take_launch_file(window: WebviewWindow, pending: State<'_, PendingOpens>) -> Vec<String> {
    pending
        .take(window.label())
        .into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

/// Loads `path` into this window's session and records it as recent.
#[tauri::command]
pub async fn open_document(
    window: WebviewWindow,
    sessions: State<'_, Sessions>,
    recents: State<'_, Recents>,
    path: String,
) -> Result<DocumentInfo, AppError> {
    let path = resolve(&path)?;
    let (path, bytes) = blocking(move || read_file(&path).map(|bytes| (path, bytes))).await?;
    let info = DocumentInfo::new(&path, bytes.len());
    if let Err(err) = recents.lock().touch(&path) {
        eprintln!("tantou: couldn't update recent documents: {err}");
    }
    sessions.open(window.label(), path, bytes);
    Ok(info)
}

/// The working bytes of this window's document (raw binary, no JSON).
#[tauri::command]
pub fn document_bytes(
    window: WebviewWindow,
    sessions: State<'_, Sessions>,
) -> Result<Response, AppError> {
    let session = sessions.get(window.label())?;
    Ok(Response::new(session.bytes.as_ref().clone()))
}

/// Replaces the working bytes, e.g. after form fields were filled in the viewer.
#[tauri::command]
pub fn replace_document_bytes(
    window: WebviewWindow,
    sessions: State<'_, Sessions>,
    request: Request<'_>,
) -> Result<(), AppError> {
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err(AppError::Internal("expected raw PDF bytes".into()));
    };
    sessions.replace_bytes(window.label(), bytes.clone())?;
    Ok(())
}

/// Remembers the password the user typed to open this window's protected PDF,
/// so edits can be saved with the same protection.
#[tauri::command]
pub fn set_document_password(
    window: WebviewWindow,
    sessions: State<'_, Sessions>,
    password: String,
) -> Result<(), AppError> {
    sessions.set_password(window.label(), password)
}

/// Applies text, signature, rotate and delete edits; returns the new bytes.
#[tauri::command]
pub async fn apply_edits(
    window: WebviewWindow,
    sessions: State<'_, Sessions>,
    ops: Vec<EditOp>,
) -> Result<Response, AppError> {
    let session = sessions.get(window.label())?;
    let next = blocking(move || {
        Ok(tantou_engine::apply_edits_with_password(
            &session.bytes,
            &ops,
            session.password.as_deref(),
        )?)
    })
    .await?;
    let stored = sessions.replace_bytes(window.label(), next)?;
    Ok(Response::new(stored.as_ref().clone()))
}

/// Where added pages go, as the front end names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PagePosition {
    Start,
    End,
    /// After this page, counted from 1 as the user sees it.
    After(usize),
}

impl From<PagePosition> for InsertAt {
    fn from(position: PagePosition) -> Self {
        match position {
            PagePosition::Start => InsertAt::Start,
            PagePosition::End => InsertAt::End,
            PagePosition::After(0) => InsertAt::Start,
            PagePosition::After(page) => InsertAt::After(page - 1),
        }
    }
}

/// Adds the pages of other PDFs, or images as new pages, at the start or the
/// end; returns the new bytes.
#[tauri::command]
pub async fn append_files(
    window: WebviewWindow,
    sessions: State<'_, Sessions>,
    paths: Vec<String>,
    at: PagePosition,
) -> Result<Response, AppError> {
    let session = sessions.get(window.label())?;
    let next = blocking(move || {
        let sources = paths
            .iter()
            .map(|p| {
                let path = resolve(p)?;
                let bytes = read_file(&path)?;
                append_source(&path, bytes)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(tantou_engine::insert_with_password(
            &session.bytes,
            &sources,
            at.into(),
            session.password.as_deref(),
        )?)
    })
    .await?;
    let stored = sessions.replace_bytes(window.label(), next)?;
    Ok(Response::new(stored.as_ref().clone()))
}

/// Adds one blank page shaped like its neighbour; returns the new bytes.
#[tauri::command]
pub async fn add_blank_page(
    window: WebviewWindow,
    sessions: State<'_, Sessions>,
    at: PagePosition,
) -> Result<Response, AppError> {
    let session = sessions.get(window.label())?;
    let next = blocking(move || {
        Ok(tantou_engine::insert_with_password(
            &session.bytes,
            &[AppendSource::BlankPage],
            at.into(),
            session.password.as_deref(),
        )?)
    })
    .await?;
    let stored = sessions.replace_bytes(window.label(), next)?;
    Ok(Response::new(stored.as_ref().clone()))
}

/// Writes the working bytes to `path` (or back to the original file).
#[tauri::command]
pub async fn save_document(
    window: WebviewWindow,
    sessions: State<'_, Sessions>,
    recents: State<'_, Recents>,
    path: Option<String>,
) -> Result<DocumentInfo, AppError> {
    let session = sessions.get(window.label())?;
    let target = path.map(PathBuf::from).unwrap_or(session.path);
    let bytes = session.bytes;
    let target = blocking(move || {
        write_atomically(&target, &bytes)?;
        Ok(dunce::canonicalize(&target).unwrap_or(target))
    })
    .await?;
    sessions.set_path(window.label(), target.clone())?;
    if let Err(err) = recents.lock().touch(&target) {
        eprintln!("tantou: couldn't update recent documents: {err}");
    }
    let size = sessions.get(window.label())?.bytes.len();
    Ok(DocumentInfo::new(&target, size))
}

/// One part of a split: 1-based, inclusive page numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct PageRange {
    pub start: u32,
    pub end: u32,
}

/// Writes the open document as separate files, one per part, into `folder`
/// as "<name> - part <n>.pdf", never over a file that is already there. Each
/// part keeps the document's password protection. Returns the paths written.
#[tauri::command]
pub async fn split_document(
    window: WebviewWindow,
    sessions: State<'_, Sessions>,
    parts: Vec<PageRange>,
    page_count: u32,
    folder: String,
) -> Result<Vec<String>, AppError> {
    if parts.len() < 2
        || parts
            .iter()
            .any(|p| p.start == 0 || p.start > p.end || p.end > page_count)
    {
        return Err(AppError::Internal(format!(
            "invalid split of {page_count} pages: {parts:?}"
        )));
    }
    let session = sessions.get(window.label())?;
    let stem = session.path.file_stem().map_or_else(
        || "document".to_owned(),
        |s| s.to_string_lossy().into_owned(),
    );
    let folder = PathBuf::from(folder);
    blocking(move || {
        let mut written = Vec::with_capacity(parts.len());
        for (n, part) in parts.iter().enumerate() {
            // Deleting from the last page down keeps the remaining indices valid.
            let ops: Vec<EditOp> = (0..page_count)
                .rev()
                .filter(|&i| i + 1 < part.start || i + 1 > part.end)
                .map(|page_index| EditOp::DeletePage { page_index })
                .collect();
            let bytes = tantou_engine::apply_edits_with_password(
                &session.bytes,
                &ops,
                session.password.as_deref(),
            )?;
            let target = free_path(&folder, &format!("{stem} - part {}", n + 1));
            write_atomically(&target, &bytes)?;
            written.push(target.to_string_lossy().into_owned());
        }
        Ok(written)
    })
    .await
}

/// `<folder>/<name>.pdf`, or `<name> (2).pdf` and so on when that file exists.
fn free_path(folder: &Path, name: &str) -> PathBuf {
    let mut path = folder.join(format!("{name}.pdf"));
    let mut n = 2;
    while path.exists() {
        path = folder.join(format!("{name} ({n}).pdf"));
        n += 1;
    }
    path
}

/// Ends this window's session (back to the hub).
#[tauri::command]
pub fn close_document(window: WebviewWindow, sessions: State<'_, Sessions>) {
    sessions.close(window.label());
}

#[tauri::command]
pub fn list_recent(recents: State<'_, Recents>) -> Vec<RecentDocument> {
    recents.lock().list()
}

#[tauri::command]
pub fn update_recent(
    recents: State<'_, Recents>,
    path: String,
    page_count: Option<u32>,
    thumbnail: Option<String>,
) -> Result<(), AppError> {
    recents
        .lock()
        .update_details(&path, page_count, thumbnail)
        .map_err(|err| AppError::Internal(err.to_string()))
}

#[tauri::command]
pub fn remove_recent(recents: State<'_, Recents>, path: String) -> Result<(), AppError> {
    recents
        .lock()
        .remove(&path)
        .map_err(|err| AppError::Internal(err.to_string()))
}

#[tauri::command]
pub fn clear_recent(recents: State<'_, Recents>) -> Result<(), AppError> {
    recents
        .lock()
        .clear()
        .map_err(|err| AppError::Internal(err.to_string()))
}

/// The bytes of a PDF on disk, for a read-only split pane (no session, raw binary).
#[tauri::command]
pub async fn read_pdf_file(path: String) -> Result<Response, AppError> {
    let path = resolve(&path)?;
    let bytes = blocking(move || read_file(&path)).await?;
    Ok(Response::new(bytes))
}

/// Opens File Explorer with the file selected.
#[tauri::command]
pub fn reveal_in_folder(path: String) -> Result<(), AppError> {
    let mut command = std::process::Command::new("explorer.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.raw_arg(format!("/select,\"{path}\""));
    }
    #[cfg(not(windows))]
    command.arg(&path);
    command
        .spawn()
        .map(drop)
        .map_err(|err| AppError::io(Path::new(&path), FileAction::Open, err))
}

#[tauri::command]
pub fn system_info() -> SystemInfo {
    SystemInfo {
        accent_palette: platform::accent_palette()
            .map(|colors| colors.into_iter().map(platform::hex).collect()),
        glass: crate::glass::css(platform::glass_tint()),
        is_default_pdf_app: platform::is_default_pdf_app(),
        version: env!("CARGO_PKG_VERSION"),
    }
}

/// Opens Settings › Default apps on Tantou's page.
#[tauri::command]
pub fn open_default_apps_settings() -> bool {
    platform::open_default_apps_settings()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_source_should_accept_pdf_with_leading_garbage() {
        let bytes = b"\xEF\xBB\xBF%PDF-1.4 rest".to_vec();
        assert!(matches!(
            append_source(Path::new("a.pdf"), bytes),
            Ok(AppendSource::Pdf(_))
        ));
    }

    #[test]
    fn append_source_should_accept_png_and_jpeg() {
        let png = append_source(Path::new("a.png"), b"\x89PNG\r\n".to_vec());
        let jpg = append_source(Path::new("a.jpg"), vec![0xFF, 0xD8, 0xFF, 0xE0]);
        assert!(matches!(
            (png, jpg),
            (Ok(AppendSource::Image(_)), Ok(AppendSource::Image(_)))
        ));
    }

    #[test]
    fn append_source_should_reject_other_files() {
        let result = append_source(Path::new("notes.txt"), b"hello".to_vec());
        assert!(matches!(result, Err(AppError::UnsupportedFile(_))));
    }

    #[test]
    fn write_atomically_should_replace_the_target_and_leave_no_temp_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let target = dir.path().join("doc.pdf");
        fs::write(&target, b"old").expect("seed");
        write_atomically(&target, b"new").expect("save");
        let leftovers = fs::read_dir(dir.path()).expect("list").count();
        assert_eq!(
            (fs::read(&target).expect("read"), leftovers),
            (b"new".to_vec(), 1)
        );
    }

    #[test]
    fn free_path_should_number_a_name_that_is_taken() {
        let dir = tempfile::tempdir().expect("temp dir");
        fs::write(dir.path().join("a - part 1.pdf"), b"x").expect("seed");
        assert_eq!(
            free_path(dir.path(), "a - part 1"),
            dir.path().join("a - part 1 (2).pdf")
        );
    }

    #[test]
    fn write_atomically_should_report_a_missing_folder() {
        let dir = tempfile::tempdir().expect("temp dir");
        let target = dir.path().join("missing").join("doc.pdf");
        assert!(write_atomically(&target, b"x").is_err());
    }
}

/// The images, colours and fonts of one page or of the whole document.
#[tauri::command]
pub async fn document_inventory(
    window: WebviewWindow,
    sessions: State<'_, Sessions>,
    page_index: Option<u32>,
) -> Result<tantou_engine::Inventory, AppError> {
    let session = sessions.get(window.label())?;
    blocking(move || {
        Ok(tantou_engine::inventory(
            &session.bytes,
            page_index,
            session.password.as_deref(),
        )?)
    })
    .await
}

/// Images larger than this aren't read.
const MAX_IMAGE: u64 = 40 * 1024 * 1024;
const IMAGE_TYPES: [&str; 8] = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "avif"];

/// The bytes of an image file on disk or on the web (http or https).
#[tauri::command]
pub async fn image_fetch(source: String) -> Result<Response, AppError> {
    let source = source.trim().to_string();
    let fail = |m: String| AppError::Ai(m);
    if source.starts_with("http://") || source.starts_with("https://") {
        let http = reqwest::Client::builder()
            .user_agent(concat!("Tantou/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| fail(format!("Couldn't download the image: {e}")))?;
        let response = http
            .get(&source)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| fail(format!("Couldn't download the image: {e}")))?;
        if response.content_length().is_some_and(|n| n > MAX_IMAGE) {
            return Err(fail("The image is too large (over 40 MB).".into()));
        }
        let kind = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        if !kind.starts_with("image/") {
            return Err(fail(format!("That address isn't an image (it is {kind}).")));
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|e| fail(format!("Couldn't download the image: {e}")))?;
        return Ok(Response::new(bytes.to_vec()));
    }
    let path = std::path::PathBuf::from(&source);
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    if !IMAGE_TYPES.contains(&extension.as_str()) {
        return Err(fail(format!(
            "Only image files can be added ({}).",
            IMAGE_TYPES.join(", ")
        )));
    }
    blocking(move || {
        let size = std::fs::metadata(&path)
            .map_err(|e| fail(format!("Couldn't open {}: {e}", path.display())))?
            .len();
        if size > MAX_IMAGE {
            return Err(fail("The image is too large (over 40 MB).".into()));
        }
        std::fs::read(&path)
            .map(Response::new)
            .map_err(|e| fail(format!("Couldn't read {}: {e}", path.display())))
    })
    .await
}
