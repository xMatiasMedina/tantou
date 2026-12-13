//! Creating windows and routing "open this file" requests to them.
//!
//! Rules: a file that is already open gets its window focused; otherwise an
//! idle window (showing the hub) takes it; otherwise a new window opens.

use crate::glass::{self, Backdrop};
use crate::session::Sessions;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

/// Label of the first window.
pub const MAIN_WINDOW: &str = "main";
/// Tells a window that a file is waiting for it (see [`PendingOpens`]).
pub const OPEN_PENDING_EVENT: &str = "tantou://open-pending";
/// Window and caption colour where Windows can't draw acrylic: black edge to edge.
const BACKGROUND: [u8; 3] = [0, 0, 0];

static NEXT_WINDOW: AtomicU32 = AtomicU32::new(1);
/// Set once the first launch's window exists. Launches forwarded before that (the rest of
/// an Explorer selection, a moment behind the first) wait for it, so they join that window.
static STARTED: AtomicBool = AtomicBool::new(false);
/// Forwarded launches are numbered as they arrive and handled strictly in that order,
/// so an Explorer selection's files become tabs in the order Explorer sent them.
static NEXT_TICKET: AtomicU64 = AtomicU64::new(0);
static SERVING: AtomicU64 = AtomicU64::new(0);

/// Takes the next place in line; call where launches arrive in order (the event loop).
pub fn ticket() -> u64 {
    NEXT_TICKET.fetch_add(1, Ordering::AcqRel)
}

/// The longest a forwarded launch waits for the first window.
const STARTUP_WAIT: Duration = Duration::from_secs(10);

/// How soon after one launch another counts as part of the same Explorer selection:
/// Explorer opens several selected PDFs as one launch per file, a moment apart.
const SAME_SELECTION: Duration = Duration::from_millis(2500);

/// Files waiting for a window's front end to collect them, in order: the window opens
/// the first if it shows no document yet, and adds the rest as tabs.
#[derive(Debug, Default)]
pub struct PendingOpens(Mutex<HashMap<String, Vec<PathBuf>>>);

impl PendingOpens {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Vec<PathBuf>>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Queues `path` for `window`, after anything already queued.
    pub fn push(&self, window: &str, path: PathBuf) {
        self.lock().entry(window.to_owned()).or_default().push(path);
    }

    /// Removes and returns the files queued for `window`.
    pub fn take(&self, window: &str) -> Vec<PathBuf> {
        self.lock().remove(window).unwrap_or_default()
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
        app.state::<PendingOpens>().push(&label, path);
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
    tint_icon(&window, tint);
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
        STARTED.store(true, Ordering::Release);
        return Ok(());
    }
    // Several files at once open in one window: the first shows, the rest become tabs.
    let mut files = files.into_iter();
    let window = create_window(app, files.next())?;
    for file in files {
        app.state::<PendingOpens>().push(window.label(), file);
    }
    app.state::<LastRoute>().set(window.label());
    STARTED.store(true, Ordering::Release);
    Ok(())
}

/// The window that took the latest launch, and when, so the rest of an Explorer
/// selection (launched one file at a time) joins it as tabs.
#[derive(Debug, Default)]
pub struct LastRoute(Mutex<Option<(String, Instant)>>);

impl LastRoute {
    fn set(&self, window: &str) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some((window.to_owned(), Instant::now()));
    }

    fn recent(&self) -> Option<String> {
        let last = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        last.as_ref()
            .filter(|(_, at)| at.elapsed() < SAME_SELECTION)
            .map(|(label, _)| label.clone())
    }
}

/// Handles a launch forwarded by a second instance (e.g. a double-clicked PDF).
/// Files of one launch, or of launches a moment apart (an Explorer selection), go to one
/// window: the first file opens there and the rest become its tabs.
pub fn route(app: &AppHandle, files: Vec<PathBuf>, ticket: u64) {
    // Runs on its own thread, so waiting here blocks nothing else.
    let waiting = Instant::now();
    while (!STARTED.load(Ordering::Acquire) || SERVING.load(Ordering::Acquire) != ticket)
        && waiting.elapsed() < STARTUP_WAIT
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    route_files(app, files);
    SERVING.fetch_max(ticket + 1, Ordering::AcqRel);
}

fn route_files(app: &AppHandle, files: Vec<PathBuf>) {
    if files.is_empty() {
        match idle_window(app).or_else(|| app.webview_windows().into_keys().next()) {
            Some(label) => focus(app, &label),
            None => report(create_window(app, None)),
        }
        return;
    }
    let mut target = app
        .state::<LastRoute>()
        .recent()
        .filter(|label| app.get_webview_window(label).is_some());
    for file in files {
        if let Some(label) = app.state::<Sessions>().window_showing(&file) {
            focus(app, &label);
            continue;
        }
        let label = match target.clone().or_else(|| idle_window(app)) {
            Some(label) => {
                app.state::<PendingOpens>().push(&label, file);
                report(app.emit_to(label.as_str(), OPEN_PENDING_EVENT, ()));
                focus(app, &label);
                label
            }
            None => match create_window(app, Some(file)) {
                Ok(window) => window.label().to_owned(),
                Err(err) => {
                    report::<()>(Err(err));
                    continue;
                }
            },
        };
        target = Some(label);
    }
    if let Some(label) = target {
        app.state::<LastRoute>().set(&label);
    }
}

/// The app icon drawn at `size` x `size`, its hues turned by `degrees`: from the
/// installed icon's own frame for that size when it has one, so it fills the square
/// like the other taskbar icons.
#[cfg(windows)]
fn icon_at(size: u32, degrees: f32) -> Option<Vec<u8>> {
    let (png, width) = crate::icon_tint::ico_frame(include_bytes!("../icons/icon.ico"), size)?;
    let image = tauri::image::Image::from_bytes(png).ok()?;
    let mut rgba = image.rgba().to_vec();
    if width != size {
        rgba = crate::icon_tint::shrink(&rgba, width, size);
    }
    crate::icon_tint::recolour(&mut rgba, degrees);
    Some(rgba)
}

/// Tantou windows' taskbar identity (see `set_window_app_id`).
#[cfg(windows)]
const TINTED_APP_ID: &str = "com.xmatiasmedina.tantou.accent";

/// Gives the window's own icon (taskbar, title bar, Alt+Tab) the accent colour, like
/// the logo on the hub. The installed icon (Start menu, shortcuts) stays as it is.
fn tint_icon(window: &WebviewWindow, tint: Option<[u8; 3]>) {
    // Always the window's own icon, red included: left to the Start-menu shortcut, the
    // taskbar shows whatever picture Windows' icon cache still holds for it.
    let degrees = crate::icon_tint::rotation(tint);
    #[cfg(windows)]
    {
        let relaunch = std::env::current_exe()
            .map(|exe| format!("\"{}\"", exe.display()))
            .unwrap_or_default();
        let target = window.clone();
        // The window's property store is COM: work on the UI thread, where COM is set up.
        report(window.run_on_main_thread(move || {
            if let Ok(hwnd) = target.hwnd() {
                if let Err(err) =
                    crate::platform::set_window_app_id(hwnd, TINTED_APP_ID, &relaunch, "短刀")
                {
                    eprintln!("tantou: taskbar identity: {err}");
                }
                crate::platform::set_window_icons(hwnd, |size| icon_at(size, degrees));
            }
        }));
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
