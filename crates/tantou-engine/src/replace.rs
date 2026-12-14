//! Replacing words that are already on a page, in its content streams.
//!
//! In place, the text keeps its font, size, colour and position: only the
//! character codes inside the text-showing operators change, so the rest of
//! the line moves with the new width, as in a word processor. That only
//! works with letters the page's font has (embedded fonts are often subsets
//! holding just the letters the document used).
//!
//! Redrawn, the old words are taken out and replaced by an equal gap, so the
//! rest of the line stays put, and the caller draws the new words in another
//! font at the reported place, size and colour.

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Encoding, Object, ObjectId, StringFormat};

use crate::error::structure;
use crate::EngineError;

/// Content streams larger than this (decoded) are left alone.
const MAX_CONTENT: usize = 64 * 1024 * 1024;

/// What happened on one page.
#[derive(Debug, Default)]
pub(crate) struct PageResult {
    /// Occurrences replaced (or taken out, when redrawing).
    pub(crate) replaced: usize,
    /// Occurrences found whose font lacks a letter of the replacement.
    pub(crate) missing_letters: usize,
    /// Fonts that lacked letters, by name.
    pub(crate) missing_in: Vec<String>,
    /// Where to draw the new words, when redrawing.
    pub(crate) placements: Vec<Placement>,
    /// Text taken out to be drawn again in another font, and where.
    pub(crate) restyled: Vec<(Placement, String)>,
    /// Text-showing operations per font name.
    pub(crate) font_uses: Vec<(String, u32)>,
}

/// What to do with the text of a page.
pub(crate) enum Action<'a> {
    /// Replace `find` with `replace`, in place or (`redraw`) taken out.
    Replace {
        find: &'a str,
        replace: &'a str,
        redraw: bool,
    },
    /// Take out all text (or only text in fonts whose name contains
    /// `only`, ignoring case) to be drawn again.
    Restyle { only: Option<&'a str> },
    /// Count text per font; changes nothing.
    Inspect,
}

/// Where a taken-out word was.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Placement {
    /// Text space (before scaling by `font_size`) to the page's default
    /// user space, at the word's start on its baseline.
    pub(crate) matrix: [f64; 6],
    pub(crate) font_size: f64,
    pub(crate) color: [f64; 3],
}

/// How a font's character codes map to text and widths.
struct Codec<'a> {
    name: String,
    encoding: Encoding<'a>,
    /// Bytes per character code: 1 for simple fonts, 2 for Identity-H fonts.
    code_len: usize,
    /// Glyph widths in thousandths of a text unit, by code.
    widths: Widths,
    /// For embedded simple fonts: codes without a glyph can't be used.
    embedded_simple: bool,
}

enum Widths {
    Simple {
        first: i64,
        widths: Vec<f64>,
        missing: f64,
    },
    Cid {
        ranges: Vec<(u32, u32, f64)>,
        default: f64,
    },
}

impl Widths {
    fn of(&self, code: u32) -> f64 {
        match self {
            Self::Simple {
                first,
                widths,
                missing,
            } => usize::try_from(i64::from(code) - first)
                .ok()
                .and_then(|i| widths.get(i).copied())
                .unwrap_or(*missing),
            Self::Cid { ranges, default } => ranges
                .iter()
                .find(|(a, b, _)| (*a..=*b).contains(&code))
                .map_or(*default, |r| r.2),
        }
    }
}

fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Integer(i) => Some(*i as f64),
        Object::Real(r) => Some(*r),
        _ => None,
    }
}

fn resolve<'a>(doc: &'a Document, object: &'a Object) -> &'a Object {
    doc.dereference(object).map_or(object, |(_, o)| o)
}

/// The `/W` array of a CID font as (first, last, width) ranges.
fn cid_widths(doc: &Document, w: &[Object], default: f64) -> Vec<(u32, u32, f64)> {
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < w.len() {
        let Some(start) = number(&w[i]) else { break };
        let start = start as u32;
        match w.get(i + 1).map(|o| resolve(doc, o)) {
            Some(Object::Array(list)) => {
                for (k, width) in (0u32..).zip(list) {
                    ranges.push((start + k, start + k, number(width).unwrap_or(default)));
                }
                i += 2;
            }
            Some(end) => {
                let (Some(end), Some(width)) = (number(end), w.get(i + 2).and_then(number)) else {
                    break;
                };
                ranges.push((start, end as u32, width));
                i += 3;
            }
            None => break,
        }
    }
    ranges
}

impl Codec<'_> {
    fn new<'a>(doc: &'a Document, font: &'a Dictionary) -> Option<Codec<'a>> {
        let subtype = font.get(b"Subtype").and_then(Object::as_name).ok()?;
        let name = font
            .get(b"BaseFont")
            .and_then(Object::as_name)
            .map(|n| {
                let n = String::from_utf8_lossy(n).into_owned();
                // Subsets are named "ABCDEF+Name".
                match n.split_once('+') {
                    Some((tag, rest)) if tag.len() == 6 => rest.to_string(),
                    _ => n,
                }
            })
            .unwrap_or_else(|_| "the font".into());
        let encoding = font.get_font_encoding_with_limit(doc, MAX_CONTENT).ok()?;
        if subtype == b"Type0" {
            match font.get(b"Encoding").and_then(Object::as_name) {
                Ok(b"Identity-H") | Ok(b"Identity-V") => {}
                _ => return None,
            }
            if !matches!(encoding, Encoding::UnicodeMapEncoding(_)) {
                return None;
            }
            let descendant = font
                .get(b"DescendantFonts")
                .map(|d| resolve(doc, d))
                .and_then(Object::as_array)
                .ok()
                .and_then(|a| a.first())
                .map(|d| resolve(doc, d))
                .and_then(|d| d.as_dict().ok());
            let default = descendant
                .and_then(|d| d.get(b"DW").ok())
                .and_then(number)
                .unwrap_or(1000.0);
            let ranges = descendant
                .and_then(|d| d.get(b"W").ok())
                .map(|w| resolve(doc, w))
                .and_then(|w| w.as_array().ok())
                .map(|w| cid_widths(doc, w, default))
                .unwrap_or_default();
            return Some(Codec {
                name,
                encoding,
                code_len: 2,
                widths: Widths::Cid { ranges, default },
                embedded_simple: false,
            });
        }
        let first = font.get(b"FirstChar").and_then(Object::as_i64).unwrap_or(0);
        let widths: Vec<f64> = font
            .get(b"Widths")
            .map(|w| resolve(doc, w))
            .and_then(Object::as_array)
            .map(|a| {
                a.iter()
                    .map(|w| number(resolve(doc, w)).unwrap_or(0.0))
                    .collect()
            })
            .unwrap_or_default();
        // The standard 14 fonts may come without widths: Courier is 600
        // everywhere; for the others half an em is a fair guess.
        let missing = if name.starts_with("Courier") {
            600.0
        } else {
            500.0
        };
        let embedded_simple = is_embedded(doc, font) && !widths.is_empty();
        Some(Codec {
            name,
            encoding,
            code_len: 1,
            widths: Widths::Simple {
                first,
                widths,
                missing,
            },
            embedded_simple,
        })
    }

    /// The text of one character code.
    fn decode(&self, code: &[u8]) -> String {
        self.encoding.bytes_to_string(code).unwrap_or_default()
    }

    fn width(&self, code: &[u8]) -> f64 {
        let value = code.iter().fold(0u32, |v, b| (v << 8) | u32::from(*b));
        self.widths.of(value)
    }

    /// The codes for `text`, or `None` when the font can't show all of it.
    fn encode(&self, text: &str) -> Option<Vec<u8>> {
        let bytes = self.encoding.string_to_bytes(text);
        if !bytes.len().is_multiple_of(self.code_len) {
            return None;
        }
        // Characters the encoding can't express are dropped silently, so
        // decode the codes back and compare.
        let back: String = bytes
            .chunks(self.code_len)
            .map(|c| self.decode(c))
            .collect();
        if back != text {
            return None;
        }
        if self.embedded_simple && !bytes.iter().all(|b| self.width(&[*b]) > 0.0) {
            return None;
        }
        Some(bytes)
    }
}

fn is_embedded(doc: &Document, font: &Dictionary) -> bool {
    let Ok(descriptor) = font
        .get(b"FontDescriptor")
        .and_then(|d| doc.dereference(d))
        .and_then(|(_, d)| d.as_dict())
    else {
        return false;
    };
    [&b"FontFile"[..], b"FontFile2", b"FontFile3"]
        .iter()
        .any(|key| descriptor.has(key))
}

type Matrix = [f64; 6];
const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `a` then `b` (row vectors: a point goes through `a` first).
fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

fn translate(tx: f64, ty: f64, m: &Matrix) -> Matrix {
    multiply(&[1.0, 0.0, 0.0, 1.0, tx, ty], m)
}

/// The graphics and text state that place glyphs (ISO 32000-1, 9.3).
#[derive(Clone)]
struct State {
    ctm: Matrix,
    font: Option<Vec<u8>>,
    size: f64,
    char_spacing: f64,
    word_spacing: f64,
    scale: f64,
    leading: f64,
    rise: f64,
    fill: [f64; 3],
}

impl Default for State {
    fn default() -> Self {
        Self {
            ctm: IDENTITY,
            font: None,
            size: 0.0,
            char_spacing: 0.0,
            word_spacing: 0.0,
            scale: 1.0,
            leading: 0.0,
            rise: 0.0,
            fill: [0.0; 3],
        }
    }
}

fn numbers(operands: &[Object]) -> Vec<f64> {
    operands.iter().filter_map(number).collect()
}

fn matrix_of(operands: &[Object]) -> Option<Matrix> {
    let n = numbers(operands);
    (n.len() == 6).then(|| [n[0], n[1], n[2], n[3], n[4], n[5]])
}

fn colour(n: &[f64]) -> Option<[f64; 3]> {
    match n {
        [g] => Some([*g; 3]),
        [r, g, b] => Some([*r, *g, *b]),
        [c, m, y, k] => Some([
            (1.0 - c) * (1.0 - k),
            (1.0 - m) * (1.0 - k),
            (1.0 - y) * (1.0 - k),
        ]),
        _ => None,
    }
}

/// One piece of a text-showing operator: a character code, or a `TJ`
/// spacing number.
#[derive(Clone)]
enum Piece {
    Code(Vec<u8>),
    Space(Object),
}

/// Replaces every `find` with `replace` in the page's own content streams;
/// with `redraw`, takes them out and reports where they were instead.
pub(crate) fn replace_on_page(
    doc: &mut Document,
    page: ObjectId,
    find: &str,
    replace: &str,
    redraw: bool,
) -> Result<PageResult, EngineError> {
    edit_text(
        doc,
        page,
        &Action::Replace {
            find,
            replace,
            redraw,
        },
    )
}

/// Runs `action` over the text of the page's own content streams.
pub(crate) fn edit_text(
    doc: &mut Document,
    page: ObjectId,
    action: &Action,
) -> Result<PageResult, EngineError> {
    let mut result = PageResult::default();
    let mut updates = Vec::new();
    {
        let doc_ref = &*doc;
        let fonts = doc_ref.get_page_fonts(page).unwrap_or_default();
        let codecs: Vec<(Vec<u8>, Option<Codec>)> = fonts
            .iter()
            .map(|(name, font)| (name.clone(), Codec::new(doc_ref, font)))
            .collect();
        let codec_for = |name: &[u8]| {
            codecs
                .iter()
                .find(|(n, _)| n == name)
                .and_then(|(_, c)| c.as_ref())
        };
        // The state carries over from one content stream of the page to the next.
        let mut state = State::default();
        let mut saved: Vec<State> = Vec::new();
        let (mut tm, mut tlm) = (IDENTITY, IDENTITY);
        for id in doc_ref.get_page_contents(page) {
            let Ok(stream) = doc_ref.get_object(id).and_then(Object::as_stream) else {
                continue;
            };
            let Ok(data) = stream.get_plain_content_with_limit(MAX_CONTENT) else {
                continue;
            };
            let Ok(content) = Content::decode_strict(&data) else {
                continue;
            };
            let mut changed = false;
            let mut out: Vec<Operation> = Vec::with_capacity(content.operations.len());
            for mut op in content.operations {
                let n = numbers(&op.operands);
                match op.operator.as_str() {
                    "q" => saved.push(state.clone()),
                    "Q" => state = saved.pop().unwrap_or_default(),
                    "cm" => {
                        if let Some(m) = matrix_of(&op.operands) {
                            state.ctm = multiply(&m, &state.ctm);
                        }
                    }
                    "g" | "rg" | "k" | "sc" | "scn" => {
                        if let Some(c) = colour(&n) {
                            state.fill = c;
                        }
                    }
                    "BT" => (tm, tlm) = (IDENTITY, IDENTITY),
                    "Tf" => {
                        state.font = op
                            .operands
                            .first()
                            .and_then(|n| n.as_name().ok())
                            .map(<[u8]>::to_vec);
                        state.size = n.first().copied().unwrap_or(state.size);
                    }
                    "Tc" => state.char_spacing = n.first().copied().unwrap_or(0.0),
                    "Tw" => state.word_spacing = n.first().copied().unwrap_or(0.0),
                    "Tz" => state.scale = n.first().copied().unwrap_or(100.0) / 100.0,
                    "TL" => state.leading = n.first().copied().unwrap_or(0.0),
                    "Ts" => state.rise = n.first().copied().unwrap_or(0.0),
                    "Td" | "TD" => {
                        if let [tx, ty] = n[..] {
                            if op.operator == "TD" {
                                state.leading = -ty;
                            }
                            tlm = translate(tx, ty, &tlm);
                            tm = tlm;
                        }
                    }
                    "Tm" => {
                        if let Some(m) = matrix_of(&op.operands) {
                            (tm, tlm) = (m, m);
                        }
                    }
                    "T*" => {
                        tlm = translate(0.0, -state.leading, &tlm);
                        tm = tlm;
                    }
                    "Tj" | "'" | "\"" | "TJ" => {
                        if op.operator == "'" || op.operator == "\"" {
                            if let [aw, ac, ..] = n[..] {
                                state.word_spacing = aw;
                                state.char_spacing = ac;
                            }
                            tlm = translate(0.0, -state.leading, &tlm);
                            tm = tlm;
                        }
                        if let Some(codec) = state.font.as_deref().and_then(codec_for) {
                            let mut show = Show {
                                state: &state,
                                tm: &mut tm,
                                codec,
                                result: &mut result,
                            };
                            changed |= match action {
                                Action::Replace {
                                    find,
                                    replace,
                                    redraw,
                                } => show.replace(&mut op, find, replace, *redraw),
                                Action::Restyle { only } => show.restyle(&mut op, *only),
                                Action::Inspect => {
                                    show.count();
                                    show.skip(&op);
                                    false
                                }
                            };
                        }
                    }
                    _ => {}
                }
                out.push(op);
            }
            if changed {
                let bytes = Content { operations: out }.encode().map_err(structure)?;
                updates.push((id, bytes));
            }
        }
    }
    for (id, bytes) in updates {
        let stream = doc
            .get_object_mut(id)
            .and_then(Object::as_stream_mut)
            .map_err(structure)?;
        stream.set_plain_content(bytes);
        stream.compress().map_err(structure)?;
    }
    Ok(result)
}

/// One text-showing operator being searched.
struct Show<'s, 'c> {
    state: &'s State,
    tm: &'s mut Matrix,
    codec: &'s Codec<'c>,
    result: &'s mut PageResult,
}

impl Show<'_, '_> {
    fn count(&mut self) {
        let name = &self.codec.name;
        match self.result.font_uses.iter_mut().find(|(n, _)| n == name) {
            Some(entry) => entry.1 += 1,
            None => self.result.font_uses.push((name.clone(), 1)),
        }
    }

    /// The pieces of a text-showing operator, and its string format.
    fn pieces(&self, op: &Operation) -> Option<(Vec<Piece>, StringFormat)> {
        let mut format = StringFormat::Literal;
        let mut pieces = Vec::new();
        let code_len = self.codec.code_len;
        let mut split = |bytes: &[u8], fmt: &StringFormat, pieces: &mut Vec<Piece>| {
            format = *fmt;
            pieces.extend(bytes.chunks(code_len).map(|c| Piece::Code(c.to_vec())));
        };
        match op.operands.last()? {
            Object::String(bytes, fmt) if op.operator != "TJ" => split(bytes, fmt, &mut pieces),
            Object::Array(items) if op.operator == "TJ" => {
                for item in items {
                    match item {
                        Object::String(bytes, fmt) => split(bytes, fmt, &mut pieces),
                        other => pieces.push(Piece::Space(other.clone())),
                    }
                }
            }
            _ => return None,
        }
        Some((pieces, format))
    }

    /// Moves past an operator without changing it.
    fn skip(&mut self, op: &Operation) {
        if let Some((pieces, _)) = self.pieces(op) {
            self.move_by(&pieces);
        }
    }

    /// Takes out the whole text of an operator, keeping its width as a gap.
    fn restyle(&mut self, op: &mut Operation, only: Option<&str>) -> bool {
        let Some((pieces, format)) = self.pieces(op) else {
            return false;
        };
        let wanted =
            only.is_none_or(|o| self.codec.name.to_lowercase().contains(&o.to_lowercase()));
        if !wanted {
            self.move_by(&pieces);
            return false;
        }
        let s = self.state;
        // Gaps of a quarter em or more stand for spaces.
        let mut text = String::new();
        for piece in &pieces {
            match piece {
                Piece::Code(c) => text.push_str(&self.codec.decode(c)),
                Piece::Space(n) => {
                    if number(n).is_some_and(|n| n <= -250.0) && !text.ends_with(' ') {
                        text.push(' ');
                    }
                }
            }
        }
        let width: f64 = pieces.iter().map(|p| self.advance(p)).sum();
        let start = *self.tm;
        self.move_by(&pieces);
        if text.trim().is_empty() {
            return false;
        }
        self.result.restyled.push((
            Placement {
                matrix: multiply(
                    &multiply(&[s.scale, 0.0, 0.0, 1.0, 0.0, s.rise], &start),
                    &s.ctm,
                ),
                font_size: s.size,
                color: s.fill,
            },
            text,
        ));
        self.result.replaced += 1;
        if op.operator == "'" || op.operator == "\"" {
            if let Some(last) = op.operands.last_mut() {
                *last = Object::String(Vec::new(), format);
            }
        } else if s.size != 0.0 && s.scale != 0.0 {
            let kern = (-width * 1000.0 / (s.size * s.scale) * 1000.0).round() / 1000.0;
            op.operator = "TJ".into();
            op.operands = vec![Object::Array(vec![Object::Real(kern)])];
        }
        true
    }

    /// How far one piece moves the text position, in text space.
    fn advance(&self, piece: &Piece) -> f64 {
        let s = self.state;
        match piece {
            Piece::Code(code) => {
                let mut w = self.codec.width(code) / 1000.0 * s.size + s.char_spacing;
                if code.as_slice() == [32] {
                    w += s.word_spacing;
                }
                w * s.scale
            }
            Piece::Space(n) => -number(n).unwrap_or(0.0) / 1000.0 * s.size * s.scale,
        }
    }

    fn move_by(&mut self, pieces: &[Piece]) {
        let dx: f64 = pieces.iter().map(|p| self.advance(p)).sum();
        *self.tm = translate(dx, 0.0, self.tm);
    }

    /// Searches one operator; returns whether it changed.
    fn replace(&mut self, op: &mut Operation, find: &str, replace: &str, redraw: bool) -> bool {
        let is_array = op.operator == "TJ";
        let code_len = self.codec.code_len;
        let Some(operand) = op.operands.last() else {
            return false;
        };
        let mut format = StringFormat::Literal;
        let mut pieces = Vec::new();
        let mut split = |bytes: &[u8], fmt: &StringFormat, pieces: &mut Vec<Piece>| {
            format = *fmt;
            pieces.extend(bytes.chunks(code_len).map(|c| Piece::Code(c.to_vec())));
        };
        match operand {
            Object::String(bytes, fmt) if !is_array => split(bytes, fmt, &mut pieces),
            Object::Array(items) if is_array => {
                for item in items {
                    match item {
                        Object::String(bytes, fmt) => split(bytes, fmt, &mut pieces),
                        other => pieces.push(Piece::Space(other.clone())),
                    }
                }
            }
            _ => return false,
        }

        let texts: Vec<Option<String>> = pieces
            .iter()
            .map(|p| match p {
                Piece::Code(c) => Some(self.codec.decode(c)),
                Piece::Space(_) => None,
            })
            .collect();
        let joined: String = texts.iter().flatten().map(String::as_str).collect();
        if find.is_empty() || !joined.contains(find) {
            self.move_by(&pieces);
            return false;
        }
        let new_codes = if redraw {
            Some(Vec::new())
        } else {
            self.codec.encode(replace)
        };
        let Some(new_codes) = new_codes else {
            self.result.missing_letters += joined.matches(find).count();
            if !self.result.missing_in.contains(&self.codec.name) {
                self.result.missing_in.push(self.codec.name.clone());
            }
            self.move_by(&pieces);
            return false;
        };

        let mut starts = Vec::new(); // (byte offset in joined, piece index)
        let mut offset = 0;
        for (i, text) in texts.iter().enumerate() {
            if let Some(text) = text {
                starts.push((offset, i));
                offset += text.len();
            }
        }
        let piece_at = |at: usize| starts.iter().find(|(o, _)| *o == at).map(|(_, i)| *i);

        let mut out: Vec<Piece> = Vec::new();
        let mut replaced = 0;
        let mut next = 0;
        let mut search = 0;
        let start_tm = *self.tm;
        while let Some(found) = joined[search..].find(find).map(|f| f + search) {
            let end = found + find.len();
            // The match must start and end on character-code boundaries.
            let after = piece_at(end).or((end == joined.len()).then_some(pieces.len()));
            let (Some(first), Some(after)) = (piece_at(found), after) else {
                search = found + find.chars().next().map_or(1, char::len_utf8);
                continue;
            };
            out.extend(pieces[next..first].iter().cloned());
            if redraw {
                let before: f64 = pieces[..first].iter().map(|p| self.advance(p)).sum();
                let gap: f64 = pieces[first..after].iter().map(|p| self.advance(p)).sum();
                let at = translate(before, 0.0, &start_tm);
                let s = self.state;
                self.result.placements.push(Placement {
                    matrix: multiply(
                        &multiply(&[s.scale, 0.0, 0.0, 1.0, 0.0, s.rise], &at),
                        &s.ctm,
                    ),
                    font_size: s.size,
                    color: s.fill,
                });
                // A gap as wide as the old words keeps the rest in place.
                if s.size != 0.0 && s.scale != 0.0 {
                    let kern = -gap * 1000.0 / (s.size * s.scale);
                    out.push(Piece::Space(Object::Real((kern * 1000.0).round() / 1000.0)));
                }
            } else {
                out.push(Piece::Code(new_codes.clone()));
            }
            next = after;
            replaced += 1;
            search = end;
        }
        if replaced == 0 {
            self.move_by(&pieces);
            return false;
        }
        out.extend(pieces[next..].iter().cloned());
        self.result.replaced += replaced;
        *self.tm = start_tm;
        self.move_by(&out);

        let mut items: Vec<Object> = Vec::new();
        let mut run: Vec<u8> = Vec::new();
        for piece in out {
            match piece {
                Piece::Code(c) => run.extend(c),
                Piece::Space(n) => {
                    if !run.is_empty() {
                        items.push(Object::String(std::mem::take(&mut run), format));
                    }
                    items.push(n);
                }
            }
        }
        if !run.is_empty() {
            items.push(Object::String(run, format));
        }
        match op.operator.as_str() {
            "TJ" => op.operands = vec![Object::Array(items)],
            "Tj" => {
                if items.len() <= 1 && items.iter().all(|i| matches!(i, Object::String(..))) {
                    op.operands = vec![items.pop().unwrap_or(Object::String(Vec::new(), format))];
                } else {
                    op.operator = "TJ".into();
                    op.operands = vec![Object::Array(items)];
                }
            }
            // ' and " also move to the next line, which TJ doesn't: keep the
            // operator and show the text that is left (gaps can't be kept).
            _ => {
                let text: Vec<u8> = items
                    .into_iter()
                    .filter_map(|i| match i {
                        Object::String(s, _) => Some(s),
                        _ => None,
                    })
                    .flatten()
                    .collect();
                if let Some(last) = op.operands.last_mut() {
                    *last = Object::String(text, format);
                }
            }
        }
        true
    }
}
