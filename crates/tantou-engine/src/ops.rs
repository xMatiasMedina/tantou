//! Operation types sent by the front end.

use serde::{Deserialize, Serialize};

/// One edit, deserialized from the front end's JSON (`kind` is the tag).
///
/// Ops run in order; every `page_index` is 0-based and refers to the
/// document as it is when that op runs (after earlier deletions).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum EditOp {
    /// `{"kind":"text", ...TextStamp fields}`
    Text(TextStamp),
    /// `{"kind":"image", ...ImageStamp fields}`
    Image(ImageStamp),
    /// `{"kind":"ink", ...InkStamp fields}`
    Ink(InkStamp),
    /// `{"kind":"rotate","pageIndex":0,"degrees":90}`: a multiple of 90
    /// (may be negative), added to the page's effective `/Rotate`.
    Rotate {
        /// 0-based page index.
        page_index: u32,
        /// Clockwise degrees to add; must be a multiple of 90.
        degrees: i32,
    },
    /// `{"kind":"deletePage","pageIndex":3}`; deleting the last remaining
    /// page is refused.
    DeletePage {
        /// 0-based page index.
        page_index: u32,
    },
    /// `{"kind":"highlight", ...HighlightStamp fields}`: a highlight annotation.
    Highlight(HighlightStamp),
    /// `{"kind":"recolorAnnotation","pageIndex":0,"annotation":[12,0],"color":[1,1,0]}`:
    /// a new colour for a highlight annotation already on the page.
    RecolorAnnotation {
        /// 0-based page index of the page holding the annotation.
        page_index: u32,
        /// The annotation's object number and generation.
        annotation: [u32; 2],
        /// RGB components in 0..=1 (values outside are clamped).
        color: [f64; 3],
    },
    /// `{"kind":"removeAnnotation","pageIndex":0,"annotation":[12,0]}`: takes an
    /// annotation off the page.
    RemoveAnnotation {
        /// 0-based page index of the page holding the annotation.
        page_index: u32,
        /// The annotation's object number and generation.
        annotation: [u32; 2],
    },
    /// `{"kind":"replaceText","pageIndex":0,"find":"Kuro","replace":"Kira"}`:
    /// changes words already on the page, keeping their font and position.
    /// Without `pageIndex` every page is searched. Fails when nothing could
    /// be replaced.
    ReplaceText {
        /// 0-based page index, or every page when absent.
        #[serde(default)]
        page_index: Option<u32>,
        /// The exact text to find (case-sensitive).
        find: String,
        /// The text to put in its place; may be empty to remove the words.
        replace: String,
        /// Draw the new words in this font instead of changing the codes in
        /// place: the old words are taken out (the rest of the line stays
        /// where it was) and the new ones drawn at their place, size and colour.
        #[serde(default)]
        font: Option<crate::FontFile>,
    },
    /// Draws existing text again in another font, at the same place, size
    /// and colour. Without `pageIndex` every page; with `only`, just text
    /// whose PDF font name contains it (ignoring case).
    RestyleText {
        #[serde(default)]
        page_index: Option<u32>,
        #[serde(default)]
        only: Option<String>,
        font: crate::FontFile,
    },
    /// Takes an image off a page (`index` as in [`crate::list_images`]).
    RemoveImage { page_index: u32, index: u32 },
    /// Paints colours close to `from` in `to` instead. Without `pageIndex`
    /// every page. `tolerance` (0–1 per channel) defaults to 0.02.
    SwapColor {
        #[serde(default)]
        page_index: Option<u32>,
        from: [f64; 3],
        to: [f64; 3],
        #[serde(default)]
        tolerance: Option<f64>,
        #[serde(default)]
        target: crate::ColorTarget,
    },
    /// Paints the whole page in `color`, under its content. Without
    /// `pageIndex` every page.
    PageBackground {
        #[serde(default)]
        page_index: Option<u32>,
        color: [f64; 3],
    },
}

/// Marked text, saved as a standard highlight annotation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HighlightStamp {
    /// 0-based page index, against the document state when this op runs.
    pub page_index: u32,
    /// One quad per marked line, in user space, as in `/QuadPoints`:
    /// upper-left, upper-right, lower-left, lower-right corner (`x y` each).
    pub quads: Vec<[f64; 8]>,
    /// RGB components in 0..=1 (values outside are clamped).
    pub color: [f64; 3],
}

/// Text drawn with the built-in Helvetica font (WinAnsiEncoding).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextStamp {
    /// 0-based page index, against the document state when this op runs.
    pub page_index: u32,
    /// Maps text space to the page's default user space (emitted verbatim
    /// with `Tm`). Origin = left end of the first line's baseline; 1 unit =
    /// 1 pt; includes any rotation needed for rotated pages.
    pub matrix: [f64; 6],
    /// Font size in text-space units.
    pub font_size: f64,
    /// Baseline-to-baseline distance in text-space units.
    pub line_height: f64,
    /// Fill colour, RGB components in 0..=1 (values outside are clamped).
    pub color: [f64; 3],
    /// The lines to draw, top to bottom. Line breaks are not allowed inside
    /// a line. With the built-in font every character must pass
    /// [`crate::is_winansi_encodable`]; with `font`, the font must have it.
    pub lines: Vec<String>,
    /// A TrueType or OpenType font to embed; the built-in Helvetica when absent.
    #[serde(default)]
    pub font: Option<crate::FontFile>,
}

/// A PNG image drawn on a page; transparency is kept through a soft mask.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageStamp {
    /// 0-based page index, against the document state when this op runs.
    pub page_index: u32,
    /// Maps the image unit square to the page's default user space (emitted
    /// as `cm`): `(0,0)` is the image's bottom-left corner, `(0,1)` its top-left.
    pub matrix: [f64; 6],
    /// PNG bytes (any colour type or bit depth). In JSON: a standard base64
    /// string; a `data:image/png;base64,` prefix is accepted too.
    #[serde(with = "base64_bytes")]
    pub png: Vec<u8>,
}

/// Freehand strokes, drawn as vector paths with round caps and joins.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InkStamp {
    /// 0-based page index, against the document state when this op runs.
    pub page_index: u32,
    /// Maps stroke space to the page's default user space (emitted as `cm`).
    pub matrix: [f64; 6],
    /// Stroke colour, RGB components in 0..=1 (values outside are clamped).
    pub color: [f64; 3],
    /// Line width in stroke-space units; must be positive.
    pub width: f64,
    /// The strokes, all drawn with the same colour and width. Each is a flat
    /// list of numbers: the start point `x y`, then any number of cubic Bézier
    /// segments `x1 y1 x2 y2 x3 y3` (two control points and the end point, as
    /// for the PDF `c` operator). A stroke with no segments is drawn as a dot.
    pub strokes: Vec<Vec<f64>>,
}

/// Pages to add to a document. Built by the app from file paths (not part of
/// the JSON protocol).
#[derive(Debug, Clone)]
pub enum AppendSource {
    /// A complete PDF; all its pages are added.
    Pdf(Vec<u8>),
    /// A PNG or JPEG image; it becomes one new A4 page.
    Image(Vec<u8>),
    /// One empty page shaped like its neighbour (the first page when added
    /// at the start, the last page at the end): same media box, crop box and
    /// rotation, so it reads as one more page of the same document.
    BlankPage,
}

/// Where added pages go. Several sources keep their order either way.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InsertAt {
    /// Before the first page.
    Start,
    /// After the last page.
    #[default]
    End,
    /// Right after the page at this 0-based index (past the last page means the end).
    After(usize),
}

/// Serde adapter: `Vec<u8>` as a standard base64 string.
mod base64_bytes {
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine as _;
    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        let mut payload = text.trim();
        // Accept a data URL as produced by `canvas.toDataURL()`.
        if payload.starts_with("data:") {
            if let Some(position) = payload.find("base64,") {
                payload = &payload[position + "base64,".len()..];
            }
        }
        let compact: String = payload.split_ascii_whitespace().collect();
        STANDARD.decode(compact).map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ops_should_deserialize_from_front_end_json() {
        let json = r#"[
            {"kind":"text","pageIndex":0,"matrix":[1,0,0,1,72,700],"fontSize":12,
             "lineHeight":14.4,"color":[0,0,0],"lines":["Hola","señor"]},
            {"kind":"image","pageIndex":1,"matrix":[100,0,0,50,300,100],"png":"iVBORw0KGgo="},
            {"kind":"image","pageIndex":1,"matrix":[100,0,0,50,300,100],"png":"data:image/png;base64,iVBORw0KGgo="},
            {"kind":"rotate","pageIndex":0,"degrees":-90},
            {"kind":"deletePage","pageIndex":3},
            {"kind":"ink","pageIndex":0,"matrix":[1,0,0,-1,10,780],"color":[0,0,1],
             "width":2,"strokes":[[1,2,3,4,5,6,7,8],[9,9]]}
        ]"#;
        let ops: Vec<EditOp> = serde_json::from_str(json).expect("valid ops");
        assert_eq!(ops.len(), 6);
        match &ops[0] {
            EditOp::Text(stamp) => {
                assert_eq!(stamp.page_index, 0);
                assert_eq!(stamp.lines, vec!["Hola".to_string(), "señor".to_string()]);
                assert!((stamp.line_height - 14.4).abs() < 1e-9);
            }
            other => panic!("unexpected op {other:?}"),
        }
        for op in &ops[1..3] {
            match op {
                EditOp::Image(stamp) => assert_eq!(stamp.png, b"\x89PNG\r\n\x1a\n".to_vec()),
                other => panic!("unexpected op {other:?}"),
            }
        }
        assert!(matches!(
            ops[3],
            EditOp::Rotate {
                page_index: 0,
                degrees: -90
            }
        ));
        assert!(matches!(ops[4], EditOp::DeletePage { page_index: 3 }));
        match &ops[5] {
            EditOp::Ink(stamp) => {
                assert_eq!(stamp.strokes.len(), 2);
                assert_eq!(stamp.strokes[0].len(), 8);
                assert!((stamp.width - 2.0).abs() < 1e-9);
            }
            other => panic!("unexpected op {other:?}"),
        }
    }

    #[test]
    fn ops_should_round_trip_through_json() {
        let op = EditOp::Image(ImageStamp {
            page_index: 2,
            matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            png: vec![1, 2, 3, 250],
        });
        let json = serde_json::to_string(&op).expect("serialize");
        assert!(json.contains(r#""kind":"image""#));
        assert!(json.contains(r#""pageIndex":2"#));
        let back: EditOp = serde_json::from_str(&json).expect("deserialize");
        match back {
            EditOp::Image(stamp) => assert_eq!(stamp.png, vec![1, 2, 3, 250]),
            other => panic!("unexpected op {other:?}"),
        }
        let rotate = serde_json::to_string(&EditOp::DeletePage { page_index: 3 }).expect("ok");
        assert_eq!(rotate, r#"{"kind":"deletePage","pageIndex":3}"#);
    }

    #[test]
    fn invalid_base64_should_be_rejected() {
        let json = r#"{"kind":"image","pageIndex":0,"matrix":[1,0,0,1,0,0],"png":"***"}"#;
        assert!(serde_json::from_str::<EditOp>(json).is_err());
    }
}
