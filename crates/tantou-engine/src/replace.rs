//! Replacing words that are already on a page, in its content streams.
//!
//! The text keeps its font, size, colour and position: only the character
//! codes inside the text-showing operators change, so the line after the
//! replaced word moves along with the new width, as in a word processor. A
//! replacement can only use letters the page's font has; embedded fonts are
//! often subsets holding just the letters the document used.

use lopdf::content::{Content, Operation};
use lopdf::Encoding;
use lopdf::{Dictionary, Document, Object, ObjectId, StringFormat};

use crate::error::structure;
use crate::EngineError;

/// Content streams larger than this (decoded) are left alone.
const MAX_CONTENT: usize = 64 * 1024 * 1024;

/// What happened on one page.
#[derive(Debug, Default)]
pub(crate) struct PageResult {
    /// Occurrences replaced.
    pub(crate) replaced: usize,
    /// Occurrences found whose font lacks a letter of the replacement.
    pub(crate) missing_letters: usize,
}

/// How a font's character codes map to text.
struct Codec<'a> {
    encoding: Encoding<'a>,
    /// Bytes per character code: 1 for simple fonts, 2 for Identity-H fonts.
    code_len: usize,
    /// For embedded simple fonts: which codes have a glyph (non-zero width).
    widths: Option<(i64, Vec<f64>)>,
}

impl Codec<'_> {
    fn new<'a>(doc: &'a Document, font: &'a Dictionary) -> Option<Codec<'a>> {
        let subtype = font.get(b"Subtype").and_then(Object::as_name).ok()?;
        let code_len = if subtype == b"Type0" {
            // Only fonts whose codes are 2-byte glyph ids can be re-encoded.
            match font.get(b"Encoding").and_then(Object::as_name) {
                Ok(b"Identity-H") | Ok(b"Identity-V") => 2,
                _ => return None,
            }
        } else {
            1
        };
        let encoding = font.get_font_encoding_with_limit(doc, MAX_CONTENT).ok()?;
        if code_len == 2 && !matches!(encoding, Encoding::UnicodeMapEncoding(_)) {
            return None;
        }
        let widths = (code_len == 1 && is_embedded(doc, font))
            .then(|| {
                let first = font.get(b"FirstChar").and_then(Object::as_i64).ok()?;
                let widths = doc
                    .dereference(font.get(b"Widths").ok()?)
                    .ok()?
                    .1
                    .as_array()
                    .ok()?;
                Some((
                    first,
                    widths
                        .iter()
                        .map(|w| f64::from(w.as_float().unwrap_or(0.0)))
                        .collect(),
                ))
            })
            .flatten();
        Some(Codec {
            encoding,
            code_len,
            widths,
        })
    }

    /// The text of one character code.
    fn decode(&self, code: &[u8]) -> String {
        self.encoding.bytes_to_string(code).unwrap_or_default()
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
        if let Some((first, widths)) = &self.widths {
            let has_glyph = |code: &u8| {
                usize::try_from(i64::from(*code) - first)
                    .ok()
                    .and_then(|i| widths.get(i))
                    .is_some_and(|w| *w > 0.0)
            };
            if !bytes.iter().all(has_glyph) {
                return None;
            }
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

/// One piece of a text-showing operator: a character code, or a `TJ`
/// spacing number.
enum Piece {
    Code(Vec<u8>),
    Space(Object),
}

/// Replaces every `find` with `replace` in the page's own content streams.
pub(crate) fn replace_on_page(
    doc: &mut Document,
    page: ObjectId,
    find: &str,
    replace: &str,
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
        // The font is part of the graphics state, so it follows q/Q, also
        // from one content stream of the page to the next.
        let mut font: Option<Vec<u8>> = None;
        let mut saved: Vec<Option<Vec<u8>>> = Vec::new();
        for id in doc_ref.get_page_contents(page) {
            let Ok(stream) = doc_ref.get_object(id).and_then(Object::as_stream) else {
                continue;
            };
            let Ok(data) = stream.get_plain_content_with_limit(MAX_CONTENT) else {
                continue;
            };
            let Ok(mut content) = Content::decode_strict(&data) else {
                continue;
            };
            let mut changed = false;
            for op in &mut content.operations {
                match op.operator.as_str() {
                    "q" => saved.push(font.clone()),
                    "Q" => font = saved.pop().unwrap_or(None),
                    "Tf" => {
                        font = op
                            .operands
                            .first()
                            .and_then(|n| n.as_name().ok())
                            .map(<[u8]>::to_vec)
                    }
                    "Tj" | "'" | "\"" | "TJ" => {
                        let Some(codec) = font.as_deref().and_then(codec_for) else {
                            continue;
                        };
                        let (r, m) = replace_in_operation(op, codec, find, replace);
                        result.replaced += r;
                        result.missing_letters += m;
                        changed |= r > 0;
                    }
                    _ => {}
                }
            }
            if changed {
                updates.push((id, content.encode().map_err(structure)?));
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

/// Replaces inside one `Tj`, `'`, `"` or `TJ`; returns (replaced, missing letters).
fn replace_in_operation(
    op: &mut Operation,
    codec: &Codec,
    find: &str,
    replace: &str,
) -> (usize, usize) {
    let is_array = op.operator == "TJ";
    let Some(operand) = op.operands.last_mut() else {
        return (0, 0);
    };
    let mut format = StringFormat::Literal;
    let mut pieces = Vec::new();
    let mut split = |bytes: &[u8], fmt: &StringFormat, pieces: &mut Vec<Piece>| {
        format = *fmt;
        pieces.extend(
            bytes
                .chunks(codec.code_len)
                .map(|c| Piece::Code(c.to_vec())),
        );
    };
    match operand {
        Object::String(bytes, fmt) if !is_array => split(bytes, fmt, &mut pieces),
        Object::Array(items) if is_array => {
            for item in items.iter() {
                match item {
                    Object::String(bytes, fmt) => split(bytes, fmt, &mut pieces),
                    other => pieces.push(Piece::Space(other.clone())),
                }
            }
        }
        _ => return (0, 0),
    }

    // The text of each code, and where each code starts in the joined text.
    let texts: Vec<Option<String>> = pieces
        .iter()
        .map(|p| match p {
            Piece::Code(c) => Some(codec.decode(c)),
            Piece::Space(_) => None,
        })
        .collect();
    let joined: String = texts.iter().flatten().map(String::as_str).collect();
    if find.is_empty() || !joined.contains(find) {
        return (0, 0);
    }
    let Some(new_codes) = codec.encode(replace) else {
        return (0, joined.matches(find).count());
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
    let mut next = 0; // next piece to copy
    let mut search = 0;
    while let Some(found) = joined[search..].find(find).map(|f| f + search) {
        let end = found + find.len();
        // The match must start and end on character-code boundaries.
        let (Some(first), Some(after)) = (
            piece_at(found),
            piece_at(end).or((end == joined.len()).then_some(pieces.len())),
        ) else {
            search = found + find.chars().next().map_or(1, char::len_utf8);
            continue;
        };
        out.extend(pieces[next..first].iter().map(clone_piece));
        out.push(Piece::Code(new_codes.clone()));
        next = after;
        // Spacing after the match stays; spacing inside it goes with the old word.
        replaced += 1;
        search = end;
    }
    if replaced == 0 {
        return (0, 0);
    }
    out.extend(pieces[next..].iter().map(clone_piece));

    let mut strings: Vec<Object> = Vec::new();
    let mut run: Vec<u8> = Vec::new();
    for piece in out {
        match piece {
            Piece::Code(c) => run.extend(c),
            Piece::Space(n) => {
                if !run.is_empty() {
                    strings.push(Object::String(std::mem::take(&mut run), format));
                }
                strings.push(n);
            }
        }
    }
    if is_array {
        if !run.is_empty() {
            strings.push(Object::String(run, format));
        }
        *operand = Object::Array(strings);
    } else {
        *operand = Object::String(run, format);
    }
    (replaced, 0)
}

fn clone_piece(piece: &Piece) -> Piece {
    match piece {
        Piece::Code(c) => Piece::Code(c.clone()),
        Piece::Space(n) => Piece::Space(n.clone()),
    }
}
