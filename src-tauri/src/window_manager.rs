//! Creating windows and routing "open this file" requests to them.
//!
//! Rules: a file that is already open gets its window focused; otherwise an
//! idle window (showing the hub) takes it; otherwise a new window opens.

use crate::glass::{self, Backdrop};
use crate::session::Sessions;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

/// Label of the first window.
pub const MAIN_WINDOW: &str = "main";
/// Tells a window that a file is waiting for it (see [`PendingOpens`]).
pub const OPEN_PENDING_EVENT: &str = "tantou://open-pending";
/// Window and caption colour where Windows can't draw acrylic: black edge to edge.
const BACKGROUND: [u8; 3] = [0, 0, 0];

static NEXT_WINDOW: AtomicU32 = AtomicU32::new(1);

/// Files waiting for a window's front end to collect them.
#[derive(Debug, Default)]
pub struct PendingOpens(Mutex<HashMap<String, PathBuf>>);

impl PendingOpens {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, PathBuf>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Queues `path` for `window`.
    pub fn set(&self, window: &str, path: PathBuf) {
        self.lock().insert(window.to_owned(), path);
    }

    /// Removes and returns the file queued for `window`.
    pub fn take(&self, window: &str) -> Option<PathBuf> {
        self.lock().remove(window)
    }

    fn contains(&self, window: &str) -> bool {
        self.lock().contains_key(window)
    }
}

/// Opens a new window, optionally queuing `file` for it.
pub fn create_window(app: &AppHandle, file: Option<PathBuf>) -> tauri::Result<WebviewWindow> {
    let label = if app.get_webview_window(MAIN_WINDOW).is_none() {
        MAIN_WINDOW.to_owned()
    } else {
        format!("doc-{}", NEXT_WINDOW.fetch_add(1, Ordering::Relaxed))
    };
    if let Some(path) = file {
        app.state::<PendingOpens>().set(&label, path);
    }
    let acrylic = crate::platform::acrylic_available();
    let tint = crate::platform::glass_tint();
    let page_glass = serde_json::to_string(&glass::css(tint))?;
    let builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::App("index.html".into()))
        .title("短刀")
        // The page's first frame already has the window's tint.
        .initialization_script(format!("window.__TANTOU_GLASS__ = {page_glass};"))
        .inner_size(1200.0, 860.0)
        .min_inner_size(560.0, 420.0)
        .theme(Some(tauri::Theme::Dark))
        // Shown once its backdrop is in place, so it never flashes see-through.
        .visible(false)
        // Ctrl+F, Ctrl+P, F5... belong to Tantou, not to the embedded browser.
        .browser_accelerator_keys(false)
        // With WebView2's zoom control off, touchpad pinches never reach the page.
        // It stays on so they arrive as Ctrl+wheel; the page blocks the browser's own zoom.
        .zoom_hotkeys_enabled(true);
    let window = if acrylic {
        // No background colour anywhere: the page is clear, so Windows' acrylic shows.
        builder.transparent(true).build()?
    } else {
        builder.background_color(solid_background()).build()?
    };
    #[cfg(windows)]
    if let Ok(hwnd) = window.hwnd() {
        let glassy = acrylic && crate::platform::use_acrylic(hwnd);
        if acrylic && !glassy {
            // Windows refused the acrylic: never leave a clear window without it.
            window.set_background_color(Some(solid_background()))?;
        }
        // The title bar wears the glass below it as one solid colour, kept in step
        // as Windows flattens the glass of an inactive window.
        let backdrop = if glassy {
            Backdrop::Acrylic
        } else {
            Backdrop::Solid
        };
        crate::platform::tint_caption(hwnd, glass::caption(tint, backdrop));
        let subclassed = window.clone();
        window.run_on_main_thread(move || {
            if let Ok(hwnd) = subclassed.hwnd() {
                crate::platform::follow_activation(hwnd, glassy);
            }
        })?;
    }
    window.show()?;
    Ok(window)
}

fn solid_background() -> tauri::window::Color {
    let [r, g, b] = BACKGROUND;
    tauri::window::Color(r, g, b, 255)
}

/// Opens the windows for a fresh launch: the hub, or one window per file.
pub fn open_initial(app: &AppHandle, files: Vec<PathBuf>) -> tauri::Result<()> {
    if files.is_empty() {
        create_window(app, None)?;
        return Ok(());
    }
    for file in files {
        create_window(app, Some(file))?;
    }
    Ok(())
}

/// Handles a launch forwarded by a second instance (e.g. a double-clicked PDF).
pub fn route(app: &AppHandle, files: Vec<PathBuf>) {
    if files.is_empty() {
        match idle_window(app).or_else(|| app.webview_windows().into_keys().next()) {
            Some(label) => focus(app, &label),
            None => report(create_window(app, None)),
        }
        return;
    }
    for file in files {
        if let Some(label) = app.state::<Sessions>().window_showing(&file) {
            focus(app, &label);
        } else if let Some(label) = idle_window(app) {
            app.state::<PendingOpens>().set(&label, file);
            report(app.emit_to(label.as_str(), OPEN_PENDING_EVENT, ()));
            focus(app, &label);
        } else {
            report(create_window(app, Some(file)));
        }
    }
}

/// A window showing the hub with nothing queued for it.
fn idle_window(app: &AppHandle) -> Option<String> {
    let sessions = app.state::<Sessions>();
    let pending = app.state::<PendingOpens>();
    app.webview_windows()
        .into_keys()
        .find(|label| !sessions.has_document(label) && !pending.contains(label))
}

fn focus(app: &AppHandle, label: &str) {
    if let Some(window) = app.get_webview_window(label) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn report<T>(result: tauri::Result<T>) {
    if let Err(err) = result {
        eprintln!("tantou: window routing failed: {err}");
    }
}
