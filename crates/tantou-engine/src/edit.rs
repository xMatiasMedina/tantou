//! Applying [`EditOp`]s to a loaded document.

use std::collections::btree_map::Entry;
use std::collections::BTreeMap;
use std::fmt::Write as _;

use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};

use crate::content::{self, StackBalance};
use crate::error::structure;
use crate::font::{Embedded, FontFile};
use crate::ops::{EditOp, ImageStamp, InkStamp, TextStamp};
use crate::pagetree::{self, PageTree};
use crate::replace;
use crate::{annot, document, image, winansi, EngineError};

/// Largest coordinate or matrix entry accepted in a stamp.
const MAX_COORDINATE: f64 = 1.0e7;
/// Length of the tiny segment that stands for a single-point stroke: with
/// round caps every viewer paints it as a dot, whereas a zero-length path is
/// dropped by some renderers.
const DOT_LENGTH: f64 = 0.01;
/// Largest decompressed size of one content stream we scan.
const MAX_CONTENT_SCAN: usize = 256 * 1024 * 1024;

/// Name prefixes for the resources we add.
const FONT_PREFIX: &str = "TantouF";
const IMAGE_PREFIX: &str = "TantouIm";

/// Per-page state for pages that received stamps.
struct Overlay {
    /// The content stream appended after the page's own content.
    stream: ObjectId,
    /// Operators for that stream.
    operators: Vec<u8>,
    /// Name of our Helvetica in the page's `/Font`, once added.
    font_name: Option<String>,
    /// Names of embedded fonts in the page's `/Font`, by index in `Editor::fonts`.
    embedded_names: BTreeMap<usize, String>,
}

/// Applies ops in order to one document.
pub(crate) struct Editor<'a> {
    doc: &'a mut Document,
    tree: PageTree,
    font: Option<ObjectId>,
    overlays: BTreeMap<ObjectId, Overlay>,
    tree_changed: bool,
    uses_soft_masks: bool,
    /// Fonts embedded by this edit, written by `finish`.
    fonts: Vec<(FontFile, Embedded)>,
}

impl<'a> Editor<'a> {
    pub(crate) fn new(doc: &'a mut Document) -> Result<Self, EngineError> {
        let tree = pagetree::walk(doc)?;
        Ok(Self {
            doc,
            tree,
            font: None,
            overlays: BTreeMap::new(),
            tree_changed: false,
            uses_soft_masks: false,
            fonts: Vec::new(),
        })
    }

    pub(crate) fn apply(&mut self, op: &EditOp) -> Result<(), EngineError> {
        match op {
            EditOp::Text(stamp) => self.stamp_text(stamp),
            EditOp::Image(stamp) => self.stamp_image(stamp),
            EditOp::Ink(stamp) => self.stamp_ink(stamp),
            EditOp::Rotate {
                page_index,
                degrees,
            } => self.rotate(*page_index, *degrees),
            EditOp::DeletePage { page_index } => self.delete_page(*page_index),
            EditOp::Highlight(stamp) => {
                let page = self.page_id(stamp.page_index)?;
                annot::add_highlight(self.doc, page, stamp)
            }
            EditOp::RecolorAnnotation {
                page_index,
                annotation,
                color,
            } => {
                let page = self.page_id(*page_index)?;
                annot::recolor(self.doc, page, object_id(*annotation)?, *color)
            }
            EditOp::RemoveAnnotation {
                page_index,
                annotation,
            } => {
                let page = self.page_id(*page_index)?;
                annot::remove(self.doc, page, object_id(*annotation)?)
            }
            EditOp::ReplaceText {
                page_index,
                find,
                replace,
                font,
            } => self.replace_text(*page_index, find, replace, font.as_ref()),
            EditOp::RestyleText {
                page_index,
                only,
                font,
            } => self.restyle_text(*page_index, only.as_deref(), font),
            EditOp::RemoveImage { page_index, index } => {
                let page = self.page_id(*page_index)?;
                crate::images::remove(self.doc, page, *page_index, *index)
            }
            EditOp::SwapColor {
                page_index,
                from,
                to,
                tolerance,
                target,
            } => {
                let mut forms = std::collections::BTreeSet::new();
                let mut count = 0;
                for index in self.page_list(*page_index)? {
                    let page = self.page_id(index)?;
                    let tolerance = tolerance.unwrap_or(0.02).clamp(0.0, 1.0);
                    count += crate::colors::swap(
                        self.doc, page, *from, *to, tolerance, *target, &mut forms,
                    )?;
                }
                if count == 0 {
                    return Err(EngineError::NothingToChange(format!(
                        "Nothing is painted in {}.",
                        crate::colors::hex(*from)
                    )));
                }
                Ok(())
            }
            EditOp::PageBackground { page_index, color } => {
                for index in self.page_list(*page_index)? {
                    let page = self.page_id(index)?;
                    crate::colors::background(self.doc, page, *color)?;
                }
                Ok(())
            }
        }
    }

    /// One page, or every page.
    fn page_list(&self, page_index: Option<u32>) -> Result<Vec<u32>, EngineError> {
        Ok(match page_index {
            Some(index) => {
                self.page_id(index)?;
                vec![index]
            }
            None => (0..u32::try_from(self.tree.pages.len()).unwrap_or(u32::MAX)).collect(),
        })
    }

    fn restyle_text(
        &mut self,
        page_index: Option<u32>,
        only: Option<&str>,
        font: &FontFile,
    ) -> Result<(), EngineError> {
        let embedded = self.embedded(font)?;
        let mut restyled = 0;
        let mut missing: Vec<char> = Vec::new();
        for index in self.page_list(page_index)? {
            let page = self.page_id(index)?;
            // Check every letter before changing the page.
            let found = replace::edit_text(self.doc, page, &replace::Action::Inspect)?;
            if found.font_uses.is_empty() {
                continue;
            }
            let result = replace::edit_text(self.doc, page, &replace::Action::Restyle { only })?;
            for (placement, text) in result.restyled {
                // Letters the new font lacks keep a gap rather than failing the page.
                let shown: String = text
                    .chars()
                    .filter(|c| {
                        let ok = self.fonts[embedded].1.encode(&c.to_string()).is_ok();
                        if !ok && !missing.contains(c) {
                            missing.push(*c);
                        }
                        ok
                    })
                    .collect();
                if shown.trim().is_empty() {
                    continue;
                }
                self.stamp_text(&TextStamp {
                    page_index: index,
                    matrix: placement.matrix,
                    font_size: placement.font_size,
                    line_height: placement.font_size,
                    color: placement.color,
                    lines: vec![shown],
                    font: Some(font.clone()),
                })?;
                restyled += 1;
            }
        }
        if restyled == 0 {
            return Err(EngineError::NothingToChange(match only {
                Some(only) => format!("No editable text uses a font named like \"{only}\"."),
                None => "There is no editable text to change.".into(),
            }));
        }
        if !missing.is_empty() {
            let letters: String = missing.iter().take(20).collect();
            return Err(EngineError::Font(format!(
                "The font has no {letters:?}: choose a font that covers them."
            )));
        }
        Ok(())
    }

    fn replace_text(
        &mut self,
        page_index: Option<u32>,
        find: &str,
        replace: &str,
        font: Option<&FontFile>,
    ) -> Result<(), EngineError> {
        if find.is_empty() {
            return Err(EngineError::TextNotReplaced(
                "There is no text to look for.".into(),
            ));
        }
        // Check the font and its letters before touching any page.
        if let Some(file) = font {
            let index = self.embedded(file)?;
            self.fonts[index].1.encode(replace)?;
        }
        let pages: Vec<u32> = match page_index {
            Some(index) => {
                self.page_id(index)?;
                vec![index]
            }
            None => (0..u32::try_from(self.tree.pages.len()).unwrap_or(u32::MAX)).collect(),
        };
        let (mut replaced, mut missing) = (0, 0);
        let mut missing_in: Vec<String> = Vec::new();
        for index in pages {
            let page = self.page_id(index)?;
            let result = replace::replace_on_page(self.doc, page, find, replace, font.is_some())?;
            replaced += result.replaced;
            missing += result.missing_letters;
            for name in result.missing_in {
                if !missing_in.contains(&name) {
                    missing_in.push(name);
                }
            }
            if replace.is_empty() {
                continue;
            }
            for placement in result.placements {
                self.stamp_text(&TextStamp {
                    page_index: index,
                    matrix: placement.matrix,
                    font_size: placement.font_size,
                    line_height: placement.font_size,
                    color: placement.color,
                    lines: vec![replace.to_string()],
                    font: font.cloned(),
                })?;
            }
        }
        if replaced > 0 {
            return Ok(());
        }
        let place = page_index.map_or_else(
            || "the document".to_string(),
            |i| format!("page {}", i.saturating_add(1)),
        );
        Err(EngineError::TextNotReplaced(if missing > 0 {
            format!(
                "\"{find}\" is on {place}, but its font ({}) doesn't have all the letters of \"{replace}\": the PDF only carries the letters it used. Give a font to draw the new words in.",
                missing_in.join(", ")
            )
        } else {
            format!("\"{find}\" wasn't found as editable text on {place}. It may be split into separate pieces, part of an image, or in a font that can't be edited.")
        }))
    }

    /// Writes the overlay streams and fixes up the page tree.
    pub(crate) fn finish(self) -> Result<(), EngineError> {
        for (_, font) in self.fonts {
            font.write(self.doc)?;
        }
        for overlay in self.overlays.into_values() {
            let stream = self
                .doc
                .get_object_mut(overlay.stream)
                .and_then(Object::as_stream_mut)
                .map_err(structure)?;
            stream.set_content(overlay.operators);
            stream.compress().map_err(structure)?;
        }
        if self.tree_changed {
            pagetree::recount(self.doc, self.tree.root);
        }
        if self.uses_soft_masks {
            document::require_version(self.doc, "1.4");
        }
        Ok(())
    }

    fn page_id(&self, page_index: u32) -> Result<ObjectId, EngineError> {
        usize::try_from(page_index)
            .ok()
            .and_then(|index| self.tree.pages.get(index))
            .map(|entry| entry.id)
            .ok_or(EngineError::PageOutOfRange {
                page_index,
                page_count: u32::try_from(self.tree.pages.len()).unwrap_or(u32::MAX),
            })
    }

    fn stamp_text(&mut self, stamp: &TextStamp) -> Result<(), EngineError> {
        check_matrix(&stamp.matrix)?;
        check_number("font size", stamp.font_size)?;
        if stamp.font_size <= 0.0 {
            return Err(EngineError::InvalidStamp(
                "font size must be positive".into(),
            ));
        }
        check_number("line height", stamp.line_height)?;
        if stamp.color.iter().any(|c| !c.is_finite()) {
            return Err(EngineError::InvalidStamp("colour is not a number".into()));
        }
        let page = self.page_id(stamp.page_index)?;
        let (lines, font) = match &stamp.font {
            Some(file) => {
                let index = self.embedded(file)?;
                let lines = stamp
                    .lines
                    .iter()
                    .map(|line| self.fonts[index].1.encode(line))
                    .collect::<Result<Vec<_>, _>>()?;
                if lines.iter().all(Vec::is_empty) {
                    return Ok(());
                }
                (lines, self.page_embedded_font(page, index)?)
            }
            None => {
                let lines = stamp
                    .lines
                    .iter()
                    .map(|line| winansi::encode_line(line))
                    .collect::<Result<Vec<_>, _>>()?;
                if lines.iter().all(Vec::is_empty) {
                    return Ok(());
                }
                (lines, self.page_font(page)?)
            }
        };

        let [r, g, b] = stamp.color.map(|c| content::num(c.clamp(0.0, 1.0)));
        let mut ops = String::new();
        // Writing to a String cannot fail.
        let _ = write!(
            ops,
            "q\nBT\n/{font} {size} Tf\n0 Tc 0 Tw 100 Tz 0 TL 0 Ts 0 Tr\n{r} {g} {b} rg\n{m} Tm\n",
            size = content::num(stamp.font_size),
            m = content::matrix(&stamp.matrix),
        );
        let next_line = format!("0 {} Td\n", content::num(-stamp.line_height));
        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                ops.push_str(&next_line);
            }
            if !line.is_empty() {
                ops.push('<');
                for byte in line {
                    let _ = write!(ops, "{byte:02X}");
                }
                ops.push_str("> Tj\n");
            }
        }
        ops.push_str("ET\nQ\n");
        self.push_operators(page, ops.as_bytes())
    }

    fn stamp_image(&mut self, stamp: &ImageStamp) -> Result<(), EngineError> {
        check_matrix(&stamp.matrix)?;
        let page = self.page_id(stamp.page_index)?;
        let image = image::add_png(self.doc, &stamp.png)?;
        self.uses_soft_masks |= image.has_soft_mask;
        self.overlay(page)?;
        if image.has_soft_mask {
            image::ensure_transparency_group(self.doc, page)?;
        }
        let xobjects = page_resource_dict(self.doc, page, b"XObject")?;
        let name = unique_name(xobjects, IMAGE_PREFIX);
        xobjects.set(name.as_str(), Object::Reference(image.id));
        let ops = format!("q\n{} cm\n/{name} Do\nQ\n", content::matrix(&stamp.matrix));
        self.push_operators(page, ops.as_bytes())
    }

    fn stamp_ink(&mut self, stamp: &InkStamp) -> Result<(), EngineError> {
        check_matrix(&stamp.matrix)?;
        check_number("line width", stamp.width)?;
        if stamp.width <= 0.0 {
            return Err(EngineError::InvalidStamp(
                "line width must be positive".into(),
            ));
        }
        if stamp.color.iter().any(|c| !c.is_finite()) {
            return Err(EngineError::InvalidStamp("colour is not a number".into()));
        }
        for stroke in &stamp.strokes {
            if stroke.len() < 2 || (stroke.len() - 2) % 6 != 0 {
                return Err(EngineError::InvalidStamp(
                    "a stroke must be a start point followed by whole curve segments".into(),
                ));
            }
            for value in stroke {
                check_number("stroke coordinate", *value)?;
            }
        }
        let page = self.page_id(stamp.page_index)?;
        if stamp.strokes.is_empty() {
            return Ok(());
        }

        let [r, g, b] = stamp.color.map(|c| content::num(c.clamp(0.0, 1.0)));
        let mut ops = String::new();
        // Writing to a String cannot fail.
        let _ = write!(
            ops,
            "q\n{m} cm\n{w} w 1 J 1 j [] 0 d\n{r} {g} {b} RG\n",
            m = content::matrix(&stamp.matrix),
            w = content::num(stamp.width),
        );
        for stroke in &stamp.strokes {
            let (start, segments) = stroke.split_at(2);
            let (x, y) = (start[0], start[1]);
            let _ = writeln!(ops, "{} {} m", content::num(x), content::num(y));
            if segments.is_empty() {
                let _ = writeln!(
                    ops,
                    "{} {} l",
                    content::num(x + DOT_LENGTH),
                    content::num(y)
                );
            }
            let (curves, _) = segments.as_chunks::<6>();
            for curve in curves {
                let numbers = curve.map(content::num);
                let _ = writeln!(ops, "{} c", numbers.join(" "));
            }
        }
        ops.push_str("S\nQ\n");
        self.push_operators(page, ops.as_bytes())
    }

    fn rotate(&mut self, page_index: u32, degrees: i32) -> Result<(), EngineError> {
        if degrees % 90 != 0 {
            return Err(EngineError::InvalidRotation(degrees));
        }
        let page = self.page_id(page_index)?;
        let current = pagetree::effective_rotation(self.doc, page);
        let rotation = (current + i64::from(degrees)).rem_euclid(360);
        self.doc
            .get_dictionary_mut(page)
            .map_err(structure)?
            .set("Rotate", rotation);
        Ok(())
    }

    fn delete_page(&mut self, page_index: u32) -> Result<(), EngineError> {
        self.page_id(page_index)?;
        if self.tree.pages.len() <= 1 {
            return Err(EngineError::CannotDeleteLastPage);
        }
        let index =
            usize::try_from(page_index).map_err(|_| EngineError::invalid("page index overflow"))?;
        let entry = self.tree.pages[index].clone();
        pagetree::remove_page(self.doc, &entry)?;
        self.tree = pagetree::walk(self.doc)?;
        self.tree_changed = true;
        Ok(())
    }

    fn push_operators(&mut self, page: ObjectId, ops: &[u8]) -> Result<(), EngineError> {
        self.overlay(page)?.operators.extend_from_slice(ops);
        Ok(())
    }

    /// The page's overlay, wrapping the page on first use.
    fn overlay(&mut self, page: ObjectId) -> Result<&mut Overlay, EngineError> {
        match self.overlays.entry(page) {
            Entry::Occupied(entry) => Ok(entry.into_mut()),
            Entry::Vacant(entry) => Ok(entry.insert(wrap_page(self.doc, page)?)),
        }
    }

    /// The index in `fonts` of `file`, loading it on first use.
    fn embedded(&mut self, file: &FontFile) -> Result<usize, EngineError> {
        if let Some(index) = self.fonts.iter().position(|(f, _)| f == file) {
            return Ok(index);
        }
        let font = Embedded::load(self.doc, file)?;
        self.fonts.push((file.clone(), font));
        Ok(self.fonts.len() - 1)
    }

    /// The resource name of embedded font `index` on `page`, adding it on first use.
    fn page_embedded_font(&mut self, page: ObjectId, index: usize) -> Result<String, EngineError> {
        let id = self.fonts[index].1.id;
        let doc = &mut *self.doc;
        let overlay = match self.overlays.entry(page) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(wrap_page(doc, page)?),
        };
        if let Some(name) = overlay.embedded_names.get(&index) {
            return Ok(name.clone());
        }
        let fonts = page_resource_dict(doc, page, b"Font")?;
        let name = unique_name(fonts, FONT_PREFIX);
        fonts.set(name.as_str(), Object::Reference(id));
        overlay.embedded_names.insert(index, name.clone());
        Ok(name)
    }

    /// The resource name of our Helvetica on `page`, adding it on first use.
    fn page_font(&mut self, page: ObjectId) -> Result<String, EngineError> {
        let font = match self.font {
            Some(id) => id,
            None => {
                let font = dictionary! {
                    "Type" => "Font",
                    "Subtype" => "Type1",
                    "BaseFont" => "Helvetica",
                    "Encoding" => "WinAnsiEncoding",
                };
                let id = self.doc.try_add_object(font).map_err(structure)?;
                self.font = Some(id);
                id
            }
        };
        let doc = &mut *self.doc;
        let overlay = match self.overlays.entry(page) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(wrap_page(doc, page)?),
        };
        if let Some(name) = &overlay.font_name {
            return Ok(name.clone());
        }
        let fonts = page_resource_dict(doc, page, b"Font")?;
        let name = unique_name(fonts, FONT_PREFIX);
        fonts.set(name.as_str(), Object::Reference(font));
        overlay.font_name = Some(name.clone());
        Ok(name)
    }
}

/// Prepares a page for stamps:
/// * `/Contents` becomes `[save, original…, overlay]`, where `save` holds
///   enough `q` and the overlay starts with the matching `Q` (and `ET`) so
///   the stamps start from the page's initial graphics state whatever the
///   original content leaves behind;
/// * the page gets its own direct `/Resources` copied from the effective
///   (possibly inherited or shared) one, with `/Font` and `/XObject` made
///   direct too, so adding entries never touches dictionaries shared with
///   other pages.
fn wrap_page(doc: &mut Document, page: ObjectId) -> Result<Overlay, EngineError> {
    let original = original_contents(doc, page);
    let balance = scan_contents(doc, &original);

    let mut resources = pagetree::inherited(doc, page, b"Resources")
        .and_then(|value| pagetree::resolve_dict(doc, &value).cloned())
        .unwrap_or_default();
    for key in [&b"Font"[..], b"XObject"] {
        if let Ok(value) = resources.get(key) {
            let direct = pagetree::resolve_dict(doc, value)
                .cloned()
                .unwrap_or_default();
            resources.set(key, Object::Dictionary(direct));
        }
    }

    let save = "q\n".repeat(balance.prefix_saves());
    let mut restore = String::from("\n");
    if balance.ends_in_text_object() {
        restore.push_str("ET\n");
    }
    restore.push_str(&"Q\n".repeat(balance.suffix_restores()));

    let save_id = doc
        .try_add_object(Stream::new(Dictionary::new(), save.into_bytes()))
        .map_err(structure)?;
    let overlay_id = doc
        .try_add_object(Stream::new(Dictionary::new(), Vec::new()))
        .map_err(structure)?;

    let mut contents = Vec::with_capacity(original.len() + 2);
    contents.push(Object::Reference(save_id));
    contents.extend(original.into_iter().map(Object::Reference));
    contents.push(Object::Reference(overlay_id));

    let page_dict = doc.get_dictionary_mut(page).map_err(structure)?;
    page_dict.set("Contents", Object::Array(contents));
    page_dict.set("Resources", Object::Dictionary(resources));

    Ok(Overlay {
        stream: overlay_id,
        operators: restore.into_bytes(),
        font_name: None,
        embedded_names: BTreeMap::new(),
    })
}

/// The content streams of a page, in order (a single reference, a direct
/// array or an indirect array); entries that are not streams are dropped.
fn original_contents(doc: &Document, page: ObjectId) -> Vec<ObjectId> {
    let Ok(page_dict) = doc.get_dictionary(page) else {
        return Vec::new();
    };
    let items: Vec<Object> = match page_dict.get(b"Contents") {
        Ok(Object::Reference(id)) => match doc.get_object(*id) {
            Ok(Object::Array(items)) => items.clone(),
            Ok(Object::Stream(_)) => vec![Object::Reference(*id)],
            _ => Vec::new(),
        },
        Ok(Object::Array(items)) => items.clone(),
        _ => Vec::new(),
    };
    items
        .iter()
        .filter_map(|item| item.as_reference().ok())
        .filter(|id| matches!(doc.get_object(*id), Ok(Object::Stream(_))))
        .collect()
}

/// Measures the original content's q/Q balance. If a stream can't be
/// decoded, assumes balanced content (one `q` … `Q` pair).
fn scan_contents(doc: &Document, streams: &[ObjectId]) -> StackBalance {
    let mut balance = StackBalance::default();
    for id in streams {
        let decoded = doc
            .get_object(*id)
            .and_then(Object::as_stream)
            .and_then(|stream| stream.get_plain_content_with_limit(MAX_CONTENT_SCAN));
        match decoded {
            Ok(data) => balance.feed(&data),
            Err(_) => return StackBalance::default(),
        }
    }
    balance
}

/// The page's own `/Resources` subdictionary `key`, created if missing.
/// [`wrap_page`] has already made `/Resources` and its subdictionaries direct.
fn page_resource_dict<'d>(
    doc: &'d mut Document,
    page: ObjectId,
    key: &[u8],
) -> Result<&'d mut Dictionary, EngineError> {
    let page_dict = doc.get_dictionary_mut(page).map_err(structure)?;
    if !matches!(page_dict.get(b"Resources"), Ok(Object::Dictionary(_))) {
        page_dict.set("Resources", Dictionary::new());
    }
    let resources = page_dict
        .get_mut(b"Resources")
        .and_then(Object::as_dict_mut)
        .map_err(structure)?;
    if !matches!(resources.get(key), Ok(Object::Dictionary(_))) {
        resources.set(key, Dictionary::new());
    }
    resources
        .get_mut(key)
        .and_then(Object::as_dict_mut)
        .map_err(structure)
}

/// An object id from the front end's `[number, generation]`.
fn object_id([number, generation]: [u32; 2]) -> Result<ObjectId, EngineError> {
    let generation = u16::try_from(generation)
        .map_err(|_| EngineError::InvalidStamp("bad annotation id".into()))?;
    Ok((number, generation))
}

/// `prefix` followed by the smallest positive number not yet used as a key.
fn unique_name(dict: &Dictionary, prefix: &str) -> String {
    (1u32..)
        .map(|n| format!("{prefix}{n}"))
        .find(|name| !dict.has(name.as_bytes()))
        .unwrap_or_else(|| format!("{prefix}X"))
}

fn check_number(what: &str, value: f64) -> Result<(), EngineError> {
    if value.is_finite() && value.abs() <= MAX_COORDINATE {
        Ok(())
    } else {
        Err(EngineError::InvalidStamp(format!(
            "{what} is out of range: {value}"
        )))
    }
}

fn check_matrix(matrix: &[f64; 6]) -> Result<(), EngineError> {
    for value in matrix {
        check_number("matrix entry", *value)?;
    }
    let determinant = matrix[0] * matrix[3] - matrix[1] * matrix[2];
    if determinant.abs() < 1e-12 {
        return Err(EngineError::InvalidStamp("matrix is not invertible".into()));
    }
    Ok(())
}
