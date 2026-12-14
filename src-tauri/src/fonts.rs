//! The fonts the assistant can write with: the ones installed in Windows,
//! and free ones downloaded from Google Fonts into 短刀's own folder.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use tauri::State;
use ttf_parser::Face;

use crate::error::AppError;

/// One face of an installed or downloaded font.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FontInfo {
    pub family: String,
    /// "Regular", "Bold Italic"…
    pub style: String,
    pub bold: bool,
    pub italic: bool,
    pub path: String,
    pub index: u32,
    /// For a weight of a variable font: the axis values, such as `[["wght", 700]]`.
    #[serde(default)]
    pub variations: Vec<(String, f32)>,
    /// "windows" or "downloaded".
    pub source: String,
}

/// Common weights and their names, for variable fonts with a `wght` axis.
const WEIGHTS: [(f32, &str); 9] = [
    (100.0, "Thin"),
    (200.0, "ExtraLight"),
    (300.0, "Light"),
    (400.0, "Regular"),
    (500.0, "Medium"),
    (600.0, "SemiBold"),
    (700.0, "Bold"),
    (800.0, "ExtraBold"),
    (900.0, "Black"),
];

/// What a font file held when it was last read, so the list loads fast.
#[derive(Serialize, Deserialize)]
struct Cached {
    size: u64,
    modified: u64,
    faces: Vec<FontInfo>,
}

pub struct FontState {
    downloads: PathBuf,
    cache_file: PathBuf,
    list: Mutex<Option<Vec<FontInfo>>>,
}

impl FontState {
    pub fn new(config_dir: &Path, data_dir: &Path) -> Self {
        Self {
            downloads: data_dir.join("fonts"),
            cache_file: config_dir.join("font-cache-2.json"),
            list: Mutex::new(None),
        }
    }

    fn folders(&self) -> Vec<(PathBuf, &'static str)> {
        let mut out = Vec::new();
        if let Some(windir) = std::env::var_os("WINDIR") {
            out.push((PathBuf::from(windir).join("Fonts"), "windows"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            out.push((
                PathBuf::from(local).join("Microsoft\\Windows\\Fonts"),
                "windows",
            ));
        }
        out.push((self.downloads.clone(), "downloaded"));
        out
    }

    /// Every font face, read from disk where the cache is stale.
    fn scan(&self) -> Vec<FontInfo> {
        let mut cache: HashMap<String, Cached> = std::fs::read(&self.cache_file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let mut seen = HashMap::new();
        let mut list = Vec::new();
        for (folder, source) in self.folders() {
            for path in font_files(&folder) {
                let Ok(meta) = std::fs::metadata(&path) else {
                    continue;
                };
                let key = path.to_string_lossy().into_owned();
                let modified = meta
                    .modified()
                    .ok()
                    .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs());
                let fresh = cache
                    .get(&key)
                    .is_some_and(|c| c.size == meta.len() && c.modified == modified);
                if !fresh {
                    let faces = read_faces(&path, source);
                    cache.insert(
                        key.clone(),
                        Cached {
                            size: meta.len(),
                            modified,
                            faces,
                        },
                    );
                }
                if let Some(cached) = cache.get(&key) {
                    list.extend(cached.faces.iter().cloned());
                }
                seen.insert(key, ());
            }
        }
        cache.retain(|k, _| seen.contains_key(k));
        if let Ok(bytes) = serde_json::to_vec(&cache) {
            let _ = std::fs::write(&self.cache_file, bytes);
        }
        list.sort_by(|a, b| {
            a.family
                .to_lowercase()
                .cmp(&b.family.to_lowercase())
                .then(a.style.cmp(&b.style))
        });
        list
    }

    async fn all(&self, refresh: bool) -> Vec<FontInfo> {
        if !refresh && let Some(list) = self.list.lock().ok().and_then(|l| l.clone()) {
            return list;
        }
        let me = Self {
            downloads: self.downloads.clone(),
            cache_file: self.cache_file.clone(),
            list: Mutex::new(None),
        };
        let list = tauri::async_runtime::spawn_blocking(move || me.scan())
            .await
            .unwrap_or_default();
        if let Ok(mut slot) = self.list.lock() {
            *slot = Some(list.clone());
        }
        list
    }
}

fn font_files(folder: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(folder) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(font_files(&path));
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        if matches!(ext.as_deref(), Some("ttf" | "otf" | "ttc" | "otc")) {
            out.push(path);
        }
    }
    out
}

/// A name from the `name` table, in English when the font has it.
fn name(face: &Face, id: u16) -> Option<String> {
    let names: Vec<_> = face
        .names()
        .into_iter()
        .filter(|n| n.name_id == id && n.is_unicode())
        .collect();
    names
        .iter()
        .find(|n| n.language_id == 0x0409)
        .or(names.first())
        .and_then(|n| n.to_string())
        .filter(|s| !s.trim().is_empty())
}

fn read_faces(path: &Path, source: &str) -> Vec<FontInfo> {
    let Ok(data) = std::fs::read(path) else {
        return Vec::new();
    };
    let count = ttf_parser::fonts_in_collection(&data).unwrap_or(1);
    (0..count)
        .flat_map(|index| faces_of(&data, index, path, source))
        .collect()
}

/// One face, or for a variable font with a weight axis, one per common weight.
fn faces_of(data: &[u8], index: u32, path: &Path, source: &str) -> Vec<FontInfo> {
    let Ok(face) = Face::parse(data, index) else {
        return Vec::new();
    };
    // Fonts that forbid embedding can't go into a PDF.
    if face.permissions() == Some(ttf_parser::Permissions::Restricted) {
        return Vec::new();
    }
    let Some(family) = name(&face, 16).or_else(|| name(&face, 1)) else {
        return Vec::new();
    };
    let style = name(&face, 17)
        .or_else(|| name(&face, 2))
        .unwrap_or_else(|| "Regular".into());
    let base = FontInfo {
        family,
        style,
        bold: face.is_bold(),
        italic: face.is_italic() || face.is_oblique(),
        path: path.to_string_lossy().into_owned(),
        index,
        variations: Vec::new(),
        source: source.into(),
    };
    let weight = face
        .variation_axes()
        .into_iter()
        .find(|a| a.tag == ttf_parser::Tag::from_bytes(b"wght"));
    let Some(axis) = weight else {
        return vec![base];
    };
    WEIGHTS
        .iter()
        .filter(|(w, _)| (axis.min_value..=axis.max_value).contains(w))
        .map(|(w, name)| FontInfo {
            style: match (*name, base.italic) {
                ("Regular", true) => "Italic".to_string(),
                (_, true) => format!("{name} Italic"),
                _ => (*name).to_string(),
            },
            bold: *w >= 600.0,
            variations: vec![("wght".into(), *w)],
            ..base.clone()
        })
        .collect()
}

/// Installed and downloaded fonts whose family contains `query` (all when empty).
#[tauri::command]
pub async fn fonts_list(
    state: State<'_, FontState>,
    query: Option<String>,
) -> Result<Vec<FontInfo>, AppError> {
    let query = query.unwrap_or_default().to_lowercase();
    Ok(state
        .all(false)
        .await
        .into_iter()
        .filter(|f| query.is_empty() || f.family.to_lowercase().contains(&query))
        .collect())
}

#[derive(Deserialize)]
struct GithubEntry {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    download_url: Option<String>,
}

/// Downloads a Google Fonts family (every style) and returns its faces.
#[tauri::command]
pub async fn fonts_download(
    state: State<'_, FontState>,
    family: String,
) -> Result<Vec<FontInfo>, AppError> {
    let key: String = family
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_lowercase();
    if key.is_empty() {
        return Err(AppError::Ai(
            "Give the name of a Google Fonts family, such as Roboto.".into(),
        ));
    }
    let http = reqwest::Client::builder()
        .user_agent(concat!("Tantou/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| AppError::Ai(format!("Couldn't download fonts: {e}")))?;
    // Google Fonts publishes every family in its GitHub repository, by licence.
    let mut files = None;
    for licence in ["ofl", "apache", "ufl"] {
        let url = format!("https://api.github.com/repos/google/fonts/contents/{licence}/{key}");
        let response = http
            .get(&url)
            .send()
            .await
            .map_err(|e| AppError::Ai(format!("Couldn't reach Google Fonts: {e}")))?;
        if response.status().is_success() {
            let entries: Vec<GithubEntry> = response.json().await.map_err(|e| {
                AppError::Ai(format!("Google Fonts sent an unexpected answer: {e}"))
            })?;
            files = Some(entries);
            break;
        }
        if response.status() == reqwest::StatusCode::FORBIDDEN {
            return Err(AppError::Ai(
                "Google Fonts' download limit was reached for now. Try again in an hour.".into(),
            ));
        }
    }
    let Some(files) = files else {
        return Err(AppError::Ai(format!(
            "\"{family}\" isn't a Google Fonts family. Check the name on fonts.google.com."
        )));
    };
    let folder = state.downloads.join(&key);
    std::fs::create_dir_all(&folder).map_err(|source| AppError::Io {
        context: "Couldn't create the fonts folder".into(),
        source,
    })?;
    let mut saved = 0;
    for file in files.iter().filter(|f| f.kind == "file") {
        let lower = file.name.to_lowercase();
        if !(lower.ends_with(".ttf")
            || lower.ends_with(".otf")
            || lower == "ofl.txt"
            || lower == "license.txt")
        {
            continue;
        }
        let Some(url) = &file.download_url else {
            continue;
        };
        let bytes = http
            .get(url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| AppError::Ai(format!("Downloading {} failed: {e}", file.name)))?
            .bytes()
            .await
            .map_err(|e| AppError::Ai(format!("Downloading {} failed: {e}", file.name)))?;
        let target = folder.join(&file.name);
        std::fs::write(&target, &bytes).map_err(|source| AppError::Io {
            context: format!("Couldn't save {}", file.name),
            source,
        })?;
        saved += usize::from(!lower.ends_with(".txt"));
    }
    if saved == 0 {
        return Err(AppError::Ai(format!(
            "Google Fonts has no font files for \"{family}\"."
        )));
    }
    let folder_text = folder.to_string_lossy().into_owned();
    Ok(state
        .all(true)
        .await
        .into_iter()
        .filter(|f| f.path.starts_with(&folder_text))
        .collect())
}

/// Fonts tried, in order, for text the caller gave no font for.
const FALLBACKS: &[&str] = &[
    "Segoe UI",
    "Arial",
    "Yu Gothic",
    "Meiryo",
    "MS Gothic",
    "Noto Sans JP",
    "Microsoft YaHei",
    "Microsoft JhengHei",
    "Malgun Gothic",
    "Nirmala UI",
    "Segoe UI Historic",
    "Segoe UI Symbol",
];

fn covers(path: &str, index: u32, text: &str) -> bool {
    let Ok(data) = std::fs::read(path) else {
        return false;
    };
    let Ok(face) = Face::parse(&data, index) else {
        return false;
    };
    text.chars()
        .filter(|c| !c.is_whitespace())
        .all(|c| face.glyph_index(c).is_some())
}

/// A face that can show every character of `text`: from `family` when given
/// (regular first, or the bold/italic asked for), else a common Windows font.
#[tauri::command]
pub async fn fonts_pick(
    state: State<'_, FontState>,
    text: String,
    family: Option<String>,
    bold: Option<bool>,
    italic: Option<bool>,
) -> Result<Option<FontInfo>, AppError> {
    let all = state.all(false).await;
    let (bold, italic) = (bold.unwrap_or(false), italic.unwrap_or(false));
    let rank = |f: &FontInfo| {
        u8::from(f.bold != bold) * 2
            + u8::from(f.italic != italic)
            + u8::from(!f.style.eq_ignore_ascii_case("regular") && !bold && !italic)
    };
    // Among equals, the plain weight: Bold rather than SemiBold or Black.
    let plain = |f: &FontInfo| {
        let want = match (bold, italic) {
            (false, false) => "regular",
            (true, false) => "bold",
            (false, true) => "italic",
            (true, true) => "bold italic",
        };
        u8::from(!f.style.eq_ignore_ascii_case(want))
    };
    let families: Vec<String> = match &family {
        Some(f) => vec![f.clone()],
        None => {
            let cjk = text.chars().any(
                |c| matches!(u32::from(c), 0x3000..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF),
            );
            let mut list: Vec<String> = FALLBACKS.iter().map(|s| (*s).to_string()).collect();
            if cjk {
                list.rotate_left(2);
            }
            list
        }
    };
    let mut candidates = Vec::new();
    for name in &families {
        let mut faces: Vec<&FontInfo> = all
            .iter()
            .filter(|f| f.family.eq_ignore_ascii_case(name))
            .collect();
        faces.sort_by_key(|f| (rank(f), plain(f)));
        candidates.extend(faces.into_iter().take(2).cloned());
    }
    Ok(tauri::async_runtime::spawn_blocking(move || {
        candidates
            .into_iter()
            .find(|f| covers(&f.path, f.index, &text))
    })
    .await
    .unwrap_or(None))
}

/// The bytes of a listed font file, so the window can show text in it.
#[tauri::command]
pub async fn fonts_bytes(
    state: State<'_, FontState>,
    path: String,
) -> Result<tauri::ipc::Response, AppError> {
    // Only fonts in the list: this must not read any other file.
    if !state.all(false).await.iter().any(|f| f.path == path) {
        return Err(AppError::Ai("That font isn't in the font list.".into()));
    }
    let bytes = tauri::async_runtime::spawn_blocking(move || std::fs::read(path))
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?
        .map_err(|e| AppError::Ai(format!("Couldn't read the font: {e}")))?;
    Ok(tauri::ipc::Response::new(bytes))
}
