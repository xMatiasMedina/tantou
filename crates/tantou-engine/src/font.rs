//! TrueType and OpenType fonts embedded for stamped text.
//!
//! A font is written as a Type0 font with `Identity-H` encoding: each
//! character code is a 2-byte glyph id of a subset holding only the glyphs
//! the stamps used, so any script the font covers works, and a large font
//! adds only a few kilobytes.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use lopdf::{dictionary, Document, Object, ObjectId, Stream};
use serde::{Deserialize, Serialize};
use subsetter::GlyphRemapper;
use ttf_parser::{Face, Tag};

use crate::error::structure;
use crate::EngineError;

/// A font file on disk (`.ttf`, `.otf`, or one face of a `.ttc`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FontFile {
    /// Absolute path of the font file.
    pub path: String,
    /// Face index inside a collection (`.ttc`); 0 otherwise.
    #[serde(default)]
    pub index: u32,
    /// For variable fonts: axis values such as `[["wght", 700]]`.
    #[serde(default)]
    pub variations: Vec<(String, f32)>,
}

impl FontFile {
    fn coordinates(&self) -> Vec<([u8; 4], f32)> {
        self.variations
            .iter()
            .filter_map(|(tag, value)| Some((<[u8; 4]>::try_from(tag.as_bytes()).ok()?, *value)))
            .collect()
    }
}

/// A font being embedded while an edit runs.
pub(crate) struct Embedded {
    /// The Type0 font object, written by [`Embedded::write`].
    pub(crate) id: ObjectId,
    data: Vec<u8>,
    index: u32,
    variations: Vec<([u8; 4], f32)>,
    name: String,
    remapper: GlyphRemapper,
    /// Advance widths in thousandths of an em, by subset glyph id.
    widths: BTreeMap<u16, f64>,
    /// The text each subset glyph stands for.
    unicode: BTreeMap<u16, String>,
}

fn font_error(file: &FontFile, detail: impl std::fmt::Display) -> EngineError {
    EngineError::Font(format!("The font {} can't be used: {detail}", file.path))
}

/// The font's PostScript name, or its full name, from the `name` table.
fn postscript_name(face: &Face) -> Option<String> {
    let names = face.names();
    [6u16, 4, 1].iter().find_map(|id| {
        names
            .into_iter()
            .filter(|n| n.name_id == *id && n.is_unicode())
            .find_map(|n| n.to_string())
    })
}

impl Embedded {
    pub(crate) fn load(doc: &mut Document, file: &FontFile) -> Result<Self, EngineError> {
        let data = std::fs::read(&file.path).map_err(|e| font_error(file, e))?;
        let mut face = Face::parse(&data, file.index).map_err(|e| font_error(file, e))?;
        let variations = file.coordinates();
        for (tag, value) in &variations {
            face.set_variation(Tag::from_bytes(tag), *value);
        }
        let mut name = postscript_name(&face).unwrap_or_else(|| "Font".into());
        for (tag, value) in &variations {
            name.push_str(&format!(
                "-{}{}",
                String::from_utf8_lossy(tag),
                value.round()
            ));
        }
        let mut remapper = GlyphRemapper::new();
        // Glyph 0 (.notdef) is always in the subset.
        let notdef = face.glyph_hor_advance(ttf_parser::GlyphId(0)).unwrap_or(0);
        let per_em = f64::from(face.units_per_em());
        remapper.remap(0);
        Ok(Self {
            id: doc.new_object_id(),
            data,
            index: file.index,
            variations,
            name,
            remapper,
            widths: BTreeMap::from([(0, f64::from(notdef) * 1000.0 / per_em)]),
            unicode: BTreeMap::new(),
        })
    }

    /// The character codes (2 bytes each) that show `text`.
    pub(crate) fn encode(&mut self, text: &str) -> Result<Vec<u8>, EngineError> {
        let mut face = Face::parse(&self.data, self.index)
            .map_err(|e| EngineError::Font(format!("The font {} can't be used: {e}", self.name)))?;
        for (tag, value) in &self.variations {
            face.set_variation(Tag::from_bytes(tag), *value);
        }
        let per_em = f64::from(face.units_per_em());
        let mut out = Vec::with_capacity(text.len() * 2);
        for c in text.chars() {
            let glyph = face
                .glyph_index(c)
                .ok_or_else(|| EngineError::CharacterNotInFont {
                    character: c,
                    font: self.name.clone(),
                })?;
            let new = self.remapper.remap(glyph.0);
            let advance = face.glyph_hor_advance(glyph).unwrap_or(0);
            self.widths
                .insert(new, f64::from(advance) * 1000.0 / per_em);
            self.unicode.entry(new).or_insert_with(|| c.to_string());
            out.extend(new.to_be_bytes());
        }
        Ok(out)
    }

    /// Writes the subset font and its dictionaries under [`Embedded::id`].
    pub(crate) fn write(self, doc: &mut Document) -> Result<(), EngineError> {
        let fail = |detail: String| {
            EngineError::Font(format!(
                "The font {} couldn't be embedded: {detail}",
                self.name
            ))
        };
        let face = Face::parse(&self.data, self.index).map_err(|e| fail(e.to_string()))?;
        let subset = if self.variations.is_empty() {
            subsetter::subset(&self.data, self.index, &self.remapper)
        } else {
            let coordinates: Vec<(subsetter::Tag, f32)> = self
                .variations
                .iter()
                .map(|(tag, value)| (subsetter::Tag::new(tag), *value))
                .collect();
            subsetter::subset_with_variations(&self.data, self.index, &coordinates, &self.remapper)
        }
        .map_err(|e| fail(e.to_string()))?;
        let scale = 1000.0 / f64::from(face.units_per_em());

        // Subset fonts are named with six capital letters and a plus.
        let mut tag = String::new();
        let mut n = self.id.0;
        for _ in 0..6 {
            tag.push(char::from(b'A' + u8::try_from(n % 26).unwrap_or(0)));
            n /= 26;
        }
        let clean: String = self
            .name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        let base = format!("{tag}+{}", if clean.is_empty() { "Font" } else { &clean });

        let cff = Face::parse(&subset, 0).ok().and_then(|s| {
            s.raw_face()
                .table(Tag::from_bytes(b"CFF "))
                .map(<[u8]>::to_vec)
        });
        let (file_key, mut file, cid_subtype) = match cff {
            Some(table) => (
                "FontFile3",
                Stream::new(dictionary! { "Subtype" => "CIDFontType0C" }, table),
                "CIDFontType0",
            ),
            None => (
                "FontFile2",
                Stream::new(
                    dictionary! { "Length1" => i64::try_from(subset.len()).unwrap_or(0) },
                    subset,
                ),
                "CIDFontType2",
            ),
        };
        file.compress().map_err(structure)?;
        let file_id = doc.add_object(file);

        let bbox = face.global_bounding_box();
        let scaled = |v: i16| Object::Real(f64::from(v) * scale);
        let ascent = face.ascender();
        let descriptor = doc.add_object(dictionary! {
            "Type" => "FontDescriptor",
            "FontName" => Object::Name(base.clone().into_bytes()),
            "Flags" => 4,
            "FontBBox" => vec![scaled(bbox.x_min), scaled(bbox.y_min), scaled(bbox.x_max), scaled(bbox.y_max)],
            "ItalicAngle" => Object::Real(f64::from(face.italic_angle())),
            "Ascent" => scaled(ascent),
            "Descent" => scaled(face.descender()),
            "CapHeight" => scaled(face.capital_height().unwrap_or(ascent)),
            "StemV" => 80,
            file_key => file_id,
        });

        let widths: Vec<Object> = (0..self.remapper.num_gids())
            .map(|g| Object::Real(self.widths.get(&g).copied().unwrap_or(0.0)))
            .collect();
        let mut cid = dictionary! {
            "Type" => "Font",
            "Subtype" => cid_subtype,
            "BaseFont" => Object::Name(base.clone().into_bytes()),
            "CIDSystemInfo" => dictionary! {
                "Registry" => Object::string_literal("Adobe"),
                "Ordering" => Object::string_literal("Identity"),
                "Supplement" => 0,
            },
            "FontDescriptor" => descriptor,
            "W" => vec![Object::Integer(0), Object::Array(widths)],
        };
        if cid_subtype == "CIDFontType2" {
            cid.set("CIDToGIDMap", "Identity");
        }
        let cid_id = doc.add_object(cid);

        let mut to_unicode = Stream::new(
            lopdf::Dictionary::new(),
            to_unicode_cmap(&self.unicode).into_bytes(),
        );
        to_unicode.compress().map_err(structure)?;
        let to_unicode_id = doc.add_object(to_unicode);

        doc.objects.insert(
            self.id,
            Object::Dictionary(dictionary! {
                "Type" => "Font",
                "Subtype" => "Type0",
                "BaseFont" => Object::Name(base.into_bytes()),
                "Encoding" => "Identity-H",
                "DescendantFonts" => vec![Object::Reference(cid_id)],
                "ToUnicode" => to_unicode_id,
            }),
        );
        Ok(())
    }
}

/// A ToUnicode CMap mapping each 2-byte code to its text.
fn to_unicode_cmap(unicode: &BTreeMap<u16, String>) -> String {
    let mut out = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
    );
    let entries: Vec<_> = unicode.iter().collect();
    for chunk in entries.chunks(100) {
        let _ = writeln!(out, "{} beginbfchar", chunk.len());
        for (code, text) in chunk {
            let hex: String = text.encode_utf16().map(|u| format!("{u:04X}")).collect();
            let _ = writeln!(out, "<{code:04X}> <{hex}>");
        }
        out.push_str("endbfchar\n");
    }
    out.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    out
}
