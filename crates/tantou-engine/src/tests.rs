//! End-to-end tests of the public API on fixtures built with lopdf.

use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream, StringFormat};

use super::*;
use crate::image::tests::{encode_png, fake_jpeg};

const IDENTITY: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// Options for [`fixture`].
#[derive(Default, Clone)]
struct Fixture {
    pages: usize,
    /// Put `/Resources` on the `/Pages` node instead of the pages.
    inherited_resources: bool,
    /// All pages share one indirect `/Resources` with an indirect `/Font`.
    shared_resources: bool,
    /// Split each page's content into a `/Contents` array of two streams.
    contents_array: bool,
    /// `/MediaBox` for the `/Pages` node.
    media_box: Option<[i64; 4]>,
    /// `/Rotate` on the `/Pages` node.
    rotate: Option<i64>,
    /// Content placed before each page's marker text.
    prefix: Option<&'static str>,
    /// Content placed after each page's marker text.
    suffix: Option<&'static str>,
}

/// Builds a PDF whose page `n` shows the text `Page n`.
fn fixture(options: &Fixture) -> Document {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier",
    });
    let font_dict_id = doc.add_object(dictionary! { "F1" => font_id });
    let shared_resources_id = doc.add_object(dictionary! { "Font" => font_dict_id });
    let own_resources = || dictionary! { "Font" => dictionary! { "F1" => font_id } };

    let mut kids = Vec::new();
    for n in 1..=options.pages {
        let body = format!(
            "{}BT /F1 12 Tf 72 720 Td (Page {n}) Tj ET {}",
            options.prefix.unwrap_or(""),
            options.suffix.unwrap_or("")
        );
        let contents: Object = if options.contents_array {
            let (first, second) = body.split_at(body.len() / 2);
            let a = doc.add_object(Stream::new(Dictionary::new(), first.as_bytes().to_vec()));
            let b = doc.add_object(Stream::new(Dictionary::new(), second.as_bytes().to_vec()));
            Object::Array(vec![a.into(), b.into()])
        } else {
            doc.add_object(Stream::new(Dictionary::new(), body.into_bytes()))
                .into()
        };
        let mut page =
            dictionary! { "Type" => "Page", "Parent" => pages_id, "Contents" => contents };
        if options.shared_resources {
            page.set("Resources", shared_resources_id);
        } else if !options.inherited_resources {
            page.set("Resources", own_resources());
        }
        kids.push(Object::Reference(doc.add_object(page)));
    }
    let media_box = options.media_box.unwrap_or([0, 0, 595, 842]);
    let mut pages = dictionary! {
        "Type" => "Pages",
        "Kids" => kids,
        "Count" => i64::try_from(options.pages).expect("count"),
        "MediaBox" => media_box.map(Object::Integer).to_vec(),
    };
    if options.inherited_resources {
        pages.set("Resources", own_resources());
    }
    if let Some(rotate) = options.rotate {
        pages.set("Rotate", rotate);
    }
    doc.objects.insert(pages_id, Object::Dictionary(pages));
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let id = Object::String(b"tantou-engine-test".to_vec(), StringFormat::Hexadecimal);
    doc.trailer.set("ID", vec![id.clone(), id]);
    doc
}

fn save(doc: &mut Document) -> Vec<u8> {
    let mut out = Vec::new();
    doc.save_to(&mut out).expect("save fixture");
    out
}

fn pdf(options: &Fixture) -> Vec<u8> {
    save(&mut fixture(options))
}

fn pages(n: usize) -> Fixture {
    Fixture {
        pages: n,
        ..Fixture::default()
    }
}

fn load(bytes: &[u8]) -> Document {
    Document::load_mem(bytes).expect("output must load")
}

fn page_ids(doc: &Document) -> Vec<ObjectId> {
    pagetree::walk(doc)
        .expect("walk")
        .pages
        .iter()
        .map(|p| p.id)
        .collect()
}

fn page_dict(doc: &Document, index: usize) -> &Dictionary {
    doc.get_dictionary(page_ids(doc)[index]).expect("page")
}

/// All content of a page, streams joined by newlines.
fn page_content(doc: &Document, index: usize) -> String {
    let page = page_ids(doc)[index];
    let streams: Vec<ObjectId> = match page_dict(doc, index).get(b"Contents").expect("contents") {
        Object::Array(items) => items
            .iter()
            .map(|i| i.as_reference().expect("ref"))
            .collect(),
        Object::Reference(id) => vec![*id],
        other => panic!("unexpected contents {other:?} on {page:?}"),
    };
    streams
        .iter()
        .map(|id| {
            let stream = doc
                .get_object(*id)
                .and_then(Object::as_stream)
                .expect("stream");
            String::from_utf8_lossy(&stream.get_plain_content().expect("decode")).into_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn multiply(m: [f64; 6], ctm: [f64; 6]) -> [f64; 6] {
    [
        m[0] * ctm[0] + m[1] * ctm[2],
        m[0] * ctm[1] + m[1] * ctm[3],
        m[2] * ctm[0] + m[3] * ctm[2],
        m[2] * ctm[1] + m[3] * ctm[3],
        m[4] * ctm[0] + m[5] * ctm[2] + ctm[4],
        m[4] * ctm[1] + m[5] * ctm[3] + ctm[5],
    ]
}

/// The CTM in force at the last occurrence of `operator`, running only
/// `q`, `Q` (ignoring underflow, like readers do) and `cm`.
fn ctm_at_last(content: &str, operator: &str) -> [f64; 6] {
    let mut ctm = IDENTITY;
    let mut stack = Vec::new();
    let mut operands: Vec<f64> = Vec::new();
    let mut found = None;
    for token in content.split_ascii_whitespace() {
        if let Ok(value) = token.parse::<f64>() {
            operands.push(value);
            continue;
        }
        match token {
            "q" => stack.push(ctm),
            "Q" => {
                if let Some(saved) = stack.pop() {
                    ctm = saved;
                }
            }
            "cm" => {
                let n = operands.len();
                let m = [
                    operands[n - 6],
                    operands[n - 5],
                    operands[n - 4],
                    operands[n - 3],
                    operands[n - 2],
                    operands[n - 1],
                ];
                ctm = multiply(m, ctm);
            }
            t if t == operator => found = Some(ctm),
            _ => {}
        }
        operands.clear();
    }
    found.expect("operator not found")
}

fn text(page_index: u32, lines: &[&str], e: f64, f: f64) -> EditOp {
    EditOp::Text(TextStamp {
        font: None,
        page_index,
        matrix: [1.0, 0.0, 0.0, 1.0, e, f],
        font_size: 14.0,
        line_height: 16.8,
        color: [0.8, 0.1, 0.1],
        lines: lines.iter().map(|l| (*l).to_string()).collect(),
    })
}

fn signature_png() -> Vec<u8> {
    let (w, h) = (8u32, 4u32);
    let mut data = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let ink = x == y * 2;
            data.extend_from_slice(&[0, 0, 128, if ink { 255 } else { 0 }]);
        }
    }
    encode_png(
        w,
        h,
        png::ColorType::Rgba,
        png::BitDepth::Eight,
        &data,
        None,
    )
}

fn image(page_index: u32, matrix: [f64; 6]) -> EditOp {
    EditOp::Image(ImageStamp {
        page_index,
        matrix,
        png: signature_png(),
    })
}

#[test]
fn page_count_should_match_fixture() {
    assert_eq!(page_count(&pdf(&pages(3))).expect("count"), 3);
}

#[test]
fn garbage_and_empty_input_should_be_invalid_pdf() {
    assert!(matches!(page_count(b""), Err(EngineError::InvalidPdf(_))));
    assert!(matches!(
        page_count(b"hello, not a pdf"),
        Err(EngineError::InvalidPdf(_))
    ));
    let mut truncated = pdf(&pages(1));
    truncated.truncate(40);
    assert!(apply_edits(&truncated, &[]).is_err());
}

#[test]
fn round_trip_without_ops_should_keep_pages_and_content() {
    let out = apply_edits(&pdf(&pages(2)), &[]).expect("apply");
    let doc = load(&out);
    assert_eq!(page_ids(&doc).len(), 2);
    assert!(page_content(&doc, 1).contains("(Page 2) Tj"));
}

#[test]
fn text_stamp_should_write_winansi_hex_with_font_size_colour_and_matrix() {
    let out = apply_edits(
        &pdf(&pages(1)),
        &[text(0, &["Hola señor", "", "€ “ok” …"], 72.5, 700.0)],
    )
    .expect("apply");
    let doc = load(&out);
    let content = page_content(&doc, 0);
    assert!(content.contains("/TantouF1 14 Tf"), "{content}");
    assert!(content.contains("0.8 0.1 0.1 rg"), "{content}");
    assert!(content.contains("1 0 0 1 72.5 700 Tm"), "{content}");
    // "Hola señor" with ñ = F1, then an empty line (no Tj), then "€ “ok” …".
    assert!(
        content
            .contains("<486F6C61207365F16F72> Tj\n0 -16.8 Td\n0 -16.8 Td\n<8020936F6B942085> Tj"),
        "{content}"
    );
    let fonts = page_dict(&doc, 0)
        .get(b"Resources")
        .and_then(Object::as_dict)
        .and_then(|r| r.get(b"Font"))
        .and_then(Object::as_dict)
        .expect("fonts");
    let helvetica = fonts
        .get(b"TantouF1")
        .and_then(Object::as_reference)
        .expect("TantouF1");
    let font = doc.get_dictionary(helvetica).expect("font");
    assert_eq!(
        font.get(b"BaseFont").and_then(Object::as_name).ok(),
        Some(&b"Helvetica"[..])
    );
    assert_eq!(
        font.get(b"Encoding").and_then(Object::as_name).ok(),
        Some(&b"WinAnsiEncoding"[..])
    );
    assert!(fonts.has(b"F1"), "existing fonts must stay");
}

#[test]
fn text_stamp_should_survive_unbalanced_existing_content() {
    for (prefix, suffix) in [
        ("2 0 0 2 50 50 cm ", ""),                  // dangling cm, no q at all
        ("q 3 0 0 3 0 0 cm q 1 0 0 1 9 9 cm ", ""), // unclosed saves
        ("Q Q 0.5 0 0 0.5 10 10 cm ", ""),          // extra restores
        ("4 0 0 4 0 0 cm ", "BT /F1 9 Tf (left open) Tj"), // text object left open
    ] {
        let options = Fixture {
            pages: 1,
            prefix: Some(prefix),
            suffix: Some(suffix),
            ..Fixture::default()
        };
        let out = apply_edits(
            &pdf(&options),
            &[
                text(0, &["stamp"], 100.0, 100.0),
                image(0, [80.0, 0.0, 0.0, 40.0, 300.0, 300.0]),
            ],
        )
        .expect("apply");
        let content = page_content(&load(&out), 0);
        assert_eq!(
            ctm_at_last(&content, "Tm"),
            IDENTITY,
            "text CTM with prefix {prefix:?}:\n{content}"
        );
        assert_eq!(
            ctm_at_last(&content, "Do"),
            [80.0, 0.0, 0.0, 40.0, 300.0, 300.0],
            "image CTM with prefix {prefix:?}"
        );
        if !suffix.is_empty() {
            assert!(
                content.contains("(left open) Tj\n\nET\nQ\n"),
                "open text object must be closed:\n{content}"
            );
        }
    }
}

#[test]
fn stamps_should_wrap_original_content_once_per_page() {
    let options = Fixture {
        pages: 1,
        contents_array: true,
        ..Fixture::default()
    };
    let input = pdf(&options);
    let before = load(&input);
    let original: Vec<Object> = page_dict(&before, 0)
        .get(b"Contents")
        .and_then(Object::as_array)
        .expect("array")
        .clone();
    let ops = [
        text(0, &["one"], 10.0, 10.0),
        text(0, &["two"], 10.0, 30.0),
        image(0, [10.0, 0.0, 0.0, 10.0, 50.0, 50.0]),
    ];
    let out = apply_edits(&input, &ops).expect("apply");
    let doc = load(&out);
    let contents = page_dict(&doc, 0)
        .get(b"Contents")
        .and_then(Object::as_array)
        .expect("array");
    assert_eq!(
        contents.len(),
        original.len() + 2,
        "one save stream before, one overlay after"
    );
    assert_eq!(
        &contents[1..=original.len()],
        &original[..],
        "original streams kept in order"
    );
    let content = page_content(&doc, 0);
    assert_eq!(content.matches("/TantouF1 14 Tf").count(), 2, "font reused");
    assert!(content.contains("/TantouIm1 Do"));
}

#[test]
fn inherited_resources_should_be_copied_not_mutated() {
    let options = Fixture {
        pages: 2,
        inherited_resources: true,
        ..Fixture::default()
    };
    let out = apply_edits(
        &pdf(&options),
        &[
            text(0, &["x"], 10.0, 10.0),
            image(0, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
        ],
    )
    .expect("apply");
    let doc = load(&out);
    let root = pagetree::root_id(&doc).expect("root");
    let inherited = doc
        .get_dictionary(root)
        .and_then(|d| d.get(b"Resources"))
        .and_then(Object::as_dict)
        .expect("res");
    let inherited_fonts = inherited
        .get(b"Font")
        .and_then(Object::as_dict)
        .expect("fonts");
    assert!(
        !inherited_fonts.has(b"TantouF1"),
        "the shared /Pages resources must not change"
    );
    assert!(!inherited.has(b"XObject"));
    let own = page_dict(&doc, 0)
        .get(b"Resources")
        .and_then(Object::as_dict)
        .expect("own resources");
    let fonts = own.get(b"Font").and_then(Object::as_dict).expect("fonts");
    assert!(fonts.has(b"F1") && fonts.has(b"TantouF1"));
    assert!(own
        .get(b"XObject")
        .and_then(Object::as_dict)
        .expect("xobjects")
        .has(b"TantouIm1"));
    assert!(
        page_dict(&doc, 1).get(b"Resources").is_err(),
        "page 2 still inherits"
    );
}

#[test]
fn shared_resource_dicts_should_not_be_mutated() {
    let options = Fixture {
        pages: 2,
        shared_resources: true,
        ..Fixture::default()
    };
    let input = pdf(&options);
    let before = load(&input);
    let shared_id = page_dict(&before, 1)
        .get(b"Resources")
        .and_then(Object::as_reference)
        .expect("shared ref");
    let shared_before = before.get_dictionary(shared_id).expect("shared").clone();
    let out = apply_edits(
        &input,
        &[
            text(0, &["x"], 10.0, 10.0),
            image(0, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
        ],
    )
    .expect("apply");
    let doc = load(&out);
    assert_eq!(
        doc.get_dictionary(shared_id).expect("shared"),
        &shared_before
    );
    let font_dict_id = shared_before
        .get(b"Font")
        .and_then(Object::as_reference)
        .expect("font ref");
    assert!(!doc
        .get_dictionary(font_dict_id)
        .expect("fonts")
        .has(b"TantouF1"));
    assert_eq!(
        page_dict(&doc, 1)
            .get(b"Resources")
            .and_then(Object::as_reference)
            .ok(),
        Some(shared_id)
    );
    let own_fonts = page_dict(&doc, 0)
        .get(b"Resources")
        .and_then(Object::as_dict)
        .and_then(|r| r.get(b"Font"))
        .and_then(Object::as_dict)
        .expect("direct fonts");
    assert!(own_fonts.has(b"F1") && own_fonts.has(b"TantouF1"));
}

#[test]
fn resource_names_should_not_collide_with_existing_ones() {
    let mut doc = fixture(&pages(1));
    let page = page_ids(&doc)[0];
    let font = doc
        .add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Symbol" });
    let resources = doc
        .get_dictionary_mut(page)
        .and_then(|p| p.get_mut(b"Resources"))
        .and_then(Object::as_dict_mut)
        .expect("res");
    resources
        .get_mut(b"Font")
        .and_then(Object::as_dict_mut)
        .expect("fonts")
        .set("TantouF1", font);
    resources.set("XObject", dictionary! { "TantouIm1" => Object::Null });
    let out = apply_edits(
        &save(&mut doc),
        &[
            text(0, &["x"], 1.0, 1.0),
            image(0, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
        ],
    )
    .expect("apply");
    let content = page_content(&load(&out), 0);
    assert!(content.contains("/TantouF2 14 Tf"), "{content}");
    assert!(content.contains("/TantouIm2 Do"), "{content}");
}

#[test]
fn stamps_on_rotated_page_with_offset_media_box_should_be_emitted_verbatim() {
    let options = Fixture {
        pages: 1,
        rotate: Some(90),
        media_box: Some([100, 200, 712, 992]),
        ..Fixture::default()
    };
    let matrix = [0.0, 1.0, -1.0, 0.0, 650.0, 260.5];
    let mut op = text(0, &["rotated"], 0.0, 0.0);
    if let EditOp::Text(stamp) = &mut op {
        stamp.matrix = matrix;
    }
    let out = apply_edits(&pdf(&options), &[op]).expect("apply");
    let doc = load(&out);
    assert!(page_content(&doc, 0).contains("0 1 -1 0 650 260.5 Tm"));
    assert_eq!(
        pagetree::effective_rotation(&doc, page_ids(&doc)[0]),
        90,
        "stamping must not change rotation"
    );
}

#[test]
fn rotate_should_add_to_inherited_rotation_and_normalise() {
    let options = Fixture {
        pages: 2,
        rotate: Some(90),
        ..Fixture::default()
    };
    let ops = [
        EditOp::Rotate {
            page_index: 0,
            degrees: 90,
        },
        EditOp::Rotate {
            page_index: 1,
            degrees: -450,
        },
    ];
    let doc = load(&apply_edits(&pdf(&options), &ops).expect("apply"));
    let ids = page_ids(&doc);
    assert_eq!(
        doc.get_dictionary(ids[0])
            .and_then(|p| p.get(b"Rotate"))
            .and_then(Object::as_i64)
            .ok(),
        Some(180)
    );
    assert_eq!(
        doc.get_dictionary(ids[1])
            .and_then(|p| p.get(b"Rotate"))
            .and_then(Object::as_i64)
            .ok(),
        Some(0)
    );
    let again = apply_edits(
        &pdf(&pages(1)),
        &[
            EditOp::Rotate {
                page_index: 0,
                degrees: 270,
            },
            EditOp::Rotate {
                page_index: 0,
                degrees: 180,
            },
        ],
    )
    .expect("apply");
    let doc = load(&again);
    assert_eq!(pagetree::effective_rotation(&doc, page_ids(&doc)[0]), 90);
}

#[test]
fn rotate_by_non_right_angle_should_fail() {
    let result = apply_edits(
        &pdf(&pages(1)),
        &[EditOp::Rotate {
            page_index: 0,
            degrees: 45,
        }],
    );
    assert!(matches!(result, Err(EngineError::InvalidRotation(45))));
}

#[test]
fn unicode_outside_winansi_should_be_rejected() {
    let result = apply_edits(&pdf(&pages(1)), &[text(0, &["ok", "日本"], 1.0, 1.0)]);
    assert!(matches!(
        result,
        Err(EngineError::UnsupportedCharacter('日'))
    ));
}

#[test]
fn bad_numbers_should_be_rejected() {
    let mut op = text(0, &["x"], 1.0, 1.0);
    if let EditOp::Text(stamp) = &mut op {
        stamp.matrix[4] = f64::NAN;
    }
    assert!(matches!(
        apply_edits(&pdf(&pages(1)), &[op]),
        Err(EngineError::InvalidStamp(_))
    ));
    let degenerate = image(0, [0.0, 0.0, 0.0, 0.0, 1.0, 1.0]);
    assert!(matches!(
        apply_edits(&pdf(&pages(1)), &[degenerate]),
        Err(EngineError::InvalidStamp(_))
    ));
}

/// Ink in a y-down stroke space on a Letter page, the way the app sends it.
fn ink(page_index: u32, strokes: Vec<Vec<f64>>) -> EditOp {
    EditOp::Ink(InkStamp {
        page_index,
        matrix: [1.0, 0.0, 0.0, -1.0, 0.0, 792.0],
        color: [0.0, 0.2, 0.6],
        width: 2.5,
        strokes,
    })
}

fn ink_error(op: EditOp) -> Option<EngineError> {
    apply_edits(&pdf(&pages(1)), &[op]).err()
}

#[test]
fn ink_should_stroke_round_curves_with_colour_and_width() {
    let out = apply_edits(
        &pdf(&pages(1)),
        &[ink(
            0,
            vec![
                vec![10.0, 20.0, 15.0, 25.0, 20.0, 30.0, 30.0, 40.0],
                vec![100.0, 100.0, 110.0, 100.0, 120.0, 105.0, 130.0, 110.5],
            ],
        )],
    )
    .expect("apply");
    let content = page_content(&load(&out), 0);
    assert!(
        content.contains(
            "1 0 0 -1 0 792 cm\n2.5 w 1 J 1 j [] 0 d\n0 0.2 0.6 RG\n10 20 m\n15 25 20 30 30 40 c\n100 100 m\n110 100 120 105 130 110.5 c\nS\nQ"
        ),
        "{content}"
    );
}

#[test]
fn ink_should_start_from_the_page_initial_state() {
    let fixture = Fixture {
        pages: 1,
        prefix: Some("q 2 0 0 2 0 0 cm"),
        ..Fixture::default()
    };
    let out = apply_edits(&pdf(&fixture), &[ink(0, vec![vec![1.0, 1.0]])]).expect("apply");
    let content = page_content(&load(&out), 0);
    assert_eq!(
        ctm_at_last(&content, "S"),
        [1.0, 0.0, 0.0, -1.0, 0.0, 792.0]
    );
}

#[test]
fn ink_tap_should_become_a_tiny_round_segment() {
    let out = apply_edits(&pdf(&pages(1)), &[ink(0, vec![vec![50.0, 60.0]])]).expect("apply");
    let content = page_content(&load(&out), 0);
    assert!(content.contains("50 60 m\n50.01 60 l\nS"), "{content}");
}

#[test]
fn ink_without_strokes_should_leave_the_page_untouched() {
    let input = pdf(&pages(1));
    let out = apply_edits(&input, &[ink(0, vec![])]).expect("apply");
    assert_eq!(page_content(&load(&out), 0), page_content(&load(&input), 0));
}

#[test]
fn ink_with_incomplete_segments_should_be_rejected() {
    for stroke in [vec![], vec![1.0], vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0]] {
        assert!(
            matches!(
                ink_error(ink(0, vec![stroke.clone()])),
                Some(EngineError::InvalidStamp(_))
            ),
            "{stroke:?}"
        );
    }
}

#[test]
fn ink_with_bad_numbers_should_be_rejected() {
    let mut cases = Vec::new();
    for width in [0.0, -1.0, f64::NAN] {
        let mut op = ink(0, vec![vec![1.0, 1.0]]);
        if let EditOp::Ink(stamp) = &mut op {
            stamp.width = width;
        }
        cases.push(op);
    }
    cases.push(ink(0, vec![vec![1.0, f64::INFINITY]]));
    let mut bad_colour = ink(0, vec![vec![1.0, 1.0]]);
    if let EditOp::Ink(stamp) = &mut bad_colour {
        stamp.color[1] = f64::NAN;
    }
    cases.push(bad_colour);
    for op in cases {
        assert!(
            matches!(ink_error(op.clone()), Some(EngineError::InvalidStamp(_))),
            "{op:?}"
        );
    }
}

#[test]
fn ink_on_a_missing_page_should_fail() {
    assert!(matches!(
        ink_error(ink(3, vec![vec![1.0, 1.0]])),
        Some(EngineError::PageOutOfRange { page_index: 3, .. })
    ));
}

#[test]
fn page_index_out_of_range_should_fail() {
    let result = apply_edits(&pdf(&pages(2)), &[text(2, &["x"], 1.0, 1.0)]);
    assert!(matches!(
        result,
        Err(EngineError::PageOutOfRange {
            page_index: 2,
            page_count: 2
        })
    ));
}

#[test]
fn delete_page_should_update_counts_and_later_indices() {
    let ops = [
        EditOp::DeletePage { page_index: 1 },
        text(1, &["on old page 3"], 5.0, 5.0),
    ];
    let out = apply_edits(&pdf(&pages(3)), &ops).expect("apply");
    assert_eq!(page_count(&out).expect("count"), 2);
    let doc = load(&out);
    let root = pagetree::root_id(&doc).expect("root");
    assert_eq!(
        doc.get_dictionary(root)
            .and_then(|d| d.get(b"Count"))
            .and_then(Object::as_i64)
            .ok(),
        Some(2)
    );
    assert!(page_content(&doc, 0).contains("(Page 1)"));
    let last = page_content(&doc, 1);
    assert!(
        last.contains("(Page 3)") && last.contains("/TantouF1"),
        "{last}"
    );
}

#[test]
fn deleting_the_last_remaining_page_should_be_refused() {
    let result = apply_edits(
        &pdf(&pages(2)),
        &[
            EditOp::DeletePage { page_index: 0 },
            EditOp::DeletePage { page_index: 0 },
        ],
    );
    assert!(matches!(result, Err(EngineError::CannotDeleteLastPage)));
}

#[test]
fn image_stamp_should_add_xobject_with_soft_mask_and_bump_version() {
    let mut doc = fixture(&pages(1));
    doc.version = "1.3".into();
    doc.reference_table.cross_reference_type = lopdf::xref::XrefType::CrossReferenceTable;
    let input = save(&mut doc);
    assert!(input.starts_with(b"%PDF-1.3"));
    let out =
        apply_edits(&input, &[image(0, [120.0, 0.0, 0.0, 60.0, 400.0, 80.0])]).expect("apply");
    assert!(out.starts_with(b"%PDF-1.4"), "soft masks need PDF 1.4");
    let doc = load(&out);
    let xobjects = page_dict(&doc, 0)
        .get(b"Resources")
        .and_then(Object::as_dict)
        .and_then(|r| r.get(b"XObject"))
        .and_then(Object::as_dict)
        .expect("xobjects");
    let id = xobjects
        .get(b"TantouIm1")
        .and_then(Object::as_reference)
        .expect("image");
    let stream = doc
        .get_object(id)
        .and_then(Object::as_stream)
        .expect("stream");
    assert_eq!(
        stream.dict.get(b"Width").and_then(Object::as_i64).ok(),
        Some(8)
    );
    let mask = stream
        .dict
        .get(b"SMask")
        .and_then(Object::as_reference)
        .expect("smask");
    assert!(doc.get_object(mask).and_then(Object::as_stream).is_ok());
    assert!(page_content(&doc, 0).contains("q\n120 0 0 60 400 80 cm\n/TantouIm1 Do\nQ"));
}

#[test]
fn invalid_png_in_stamp_should_fail_cleanly() {
    let op = EditOp::Image(ImageStamp {
        page_index: 0,
        matrix: IDENTITY,
        png: b"not a png".to_vec(),
    });
    assert!(matches!(
        apply_edits(&pdf(&pages(1)), &[op]),
        Err(EngineError::UnsupportedImage(_))
    ));
}

#[test]
fn append_should_keep_base_pages_and_add_source_pages() {
    let mut base = fixture(&pages(2));
    let catalog = base
        .trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .expect("catalog");
    let form_marker = base.add_object(dictionary! { "Fields" => Vec::<Object>::new() });
    base.get_dictionary_mut(catalog)
        .expect("catalog")
        .set("AcroForm", form_marker);
    let source = Fixture {
        pages: 3,
        inherited_resources: true,
        rotate: Some(270),
        media_box: Some([10, 20, 410, 620]),
        ..Fixture::default()
    };
    let out = append(&save(&mut base), &[AppendSource::Pdf(pdf(&source))]).expect("append");
    assert_eq!(page_count(&out).expect("count"), 5);

    let doc = load(&out);
    let catalog = doc.catalog().expect("catalog");
    assert!(catalog.get(b"AcroForm").is_ok(), "base catalog kept");
    let root = pagetree::root_id(&doc).expect("root");
    assert_eq!(
        doc.get_dictionary(root)
            .and_then(|d| d.get(b"Count"))
            .and_then(Object::as_i64)
            .ok(),
        Some(5)
    );
    for index in 2..5 {
        let page = page_dict(&doc, index);
        assert_eq!(
            page.get(b"Parent").and_then(Object::as_reference).ok(),
            Some(root)
        );
        assert_eq!(
            page.get(b"Rotate").and_then(Object::as_i64).ok(),
            Some(270),
            "rotation materialised"
        );
        let media_box: Vec<i64> = page
            .get(b"MediaBox")
            .and_then(Object::as_array)
            .expect("box")
            .iter()
            .map(|v| v.as_i64().expect("int"))
            .collect();
        assert_eq!(media_box, vec![10, 20, 410, 620]);
        let fonts = page
            .get(b"Resources")
            .and_then(Object::as_dict)
            .and_then(|r| r.get(b"Font"))
            .and_then(Object::as_dict)
            .expect("fonts");
        let font = fonts
            .get(b"F1")
            .and_then(Object::as_reference)
            .expect("font ref");
        assert!(doc.get_dictionary(font).is_ok(), "font object copied");
        assert!(page_content(&doc, index).contains(&format!("(Page {})", index - 1)));
    }
    // Base pages untouched.
    assert!(page_content(&doc, 1).contains("(Page 2)"));
    // Exactly one catalog and one page-tree node: nothing extra copied.
    let catalogs = doc
        .objects
        .values()
        .filter(|o| o.as_dict().is_ok_and(|d| d.has_type(b"Catalog")))
        .count();
    let nodes = doc
        .objects
        .values()
        .filter(|o| o.as_dict().is_ok_and(|d| d.has_type(b"Pages")))
        .count();
    assert_eq!((catalogs, nodes), (1, 1));
}

#[test]
fn append_should_not_inherit_the_base_root_attributes() {
    let base = Fixture {
        pages: 1,
        rotate: Some(90),
        ..Fixture::default()
    };
    let out = append(&pdf(&base), &[AppendSource::Pdf(pdf(&pages(1)))]).expect("append");
    let doc = load(&out);
    let ids = page_ids(&doc);
    assert_eq!(pagetree::effective_rotation(&doc, ids[0]), 90);
    assert_eq!(pagetree::effective_rotation(&doc, ids[1]), 0);
}

fn encrypt(doc: &mut Document, owner: &str, user: &str) {
    let state = lopdf::EncryptionState::try_from(lopdf::EncryptionVersion::V2 {
        document: &*doc,
        owner_password: owner,
        user_password: user,
        key_length: 128,
        permissions: lopdf::Permissions::all(),
    })
    .expect("encryption state");
    doc.encrypt(&state).expect("encrypt");
}

#[test]
fn owner_password_only_pdf_should_open_and_keep_its_encryption() {
    let mut doc = fixture(&pages(2));
    encrypt(&mut doc, "owner-secret", "");
    let encrypted = save(&mut doc);
    assert!(Document::load_mem(&encrypted)
        .expect("load")
        .was_encrypted());
    assert_eq!(page_count(&encrypted).expect("count"), 2);
    let out = apply_edits(&encrypted, &[text(0, &["stamped"], 10.0, 10.0)]).expect("apply");
    assert_eq!(
        encryption_summary(&out, ""),
        encryption_summary(&encrypted, "")
    );
    let reloaded = load(&out);
    assert!(page_content(&reloaded, 0).contains("(Page 1)"));
    assert!(page_content(&reloaded, 0).contains("<7374616D706564> Tj"));
}

#[test]
fn user_password_pdf_should_report_encrypted() {
    let mut doc = fixture(&pages(1));
    encrypt(&mut doc, "owner-secret", "user-secret");
    let encrypted = save(&mut doc);
    assert!(matches!(
        page_count(&encrypted),
        Err(EngineError::Encrypted)
    ));
    assert!(matches!(
        apply_edits(&encrypted, &[]),
        Err(EngineError::Encrypted)
    ));
    let result = append(&pdf(&pages(1)), &[AppendSource::Pdf(encrypted)]);
    match result {
        Err(EngineError::AppendSource { index: 0, error }) => {
            assert!(matches!(*error, EngineError::Encrypted))
        }
        other => panic!("expected wrapped Encrypted, got {other:?}"),
    }
}

#[test]
fn append_of_encrypted_source_with_empty_user_password_should_work() {
    let mut source = fixture(&Fixture {
        pages: 3,
        inherited_resources: true,
        ..Fixture::default()
    });
    encrypt(&mut source, "owner-secret", "");
    let out = append(&pdf(&pages(1)), &[AppendSource::Pdf(save(&mut source))]).expect("append");
    let doc = load(&out);
    assert_eq!(page_ids(&doc).len(), 4);
    assert!(
        page_content(&doc, 3).contains("(Page 3)"),
        "decrypted content must be readable"
    );
}

#[test]
fn append_images_should_make_a4_pages_matching_orientation() {
    let wide = encode_png(
        40,
        20,
        png::ColorType::Rgb,
        png::BitDepth::Eight,
        &[200; 40 * 20 * 3],
        None,
    );
    let tall_jpeg = fake_jpeg(0xC0, 300, 600, 3, false, None);
    let rotated_jpeg = fake_jpeg(0xC0, 600, 300, 3, false, Some(6));
    let sources = [
        AppendSource::Image(wide),
        AppendSource::Image(tall_jpeg),
        AppendSource::Image(rotated_jpeg),
    ];
    let out = append(&pdf(&pages(1)), &sources).expect("append");
    let doc = load(&out);
    assert_eq!(page_ids(&doc).len(), 4);
    let size = |index: usize| -> (f64, f64) {
        let b: Vec<f64> = page_dict(&doc, index)
            .get(b"MediaBox")
            .and_then(Object::as_array)
            .expect("box")
            .iter()
            .map(|v| v.as_float_f64().expect("num"))
            .collect();
        (b[2] - b[0], b[3] - b[1])
    };
    assert_eq!(size(1), (841.89, 595.276), "wide image -> landscape");
    assert_eq!(size(2), (595.276, 841.89), "tall image -> portrait");
    assert_eq!(size(3), (595.276, 841.89), "EXIF-rotated wide JPEG is tall");
    // 40x20 fit into 841.89 x 595.276: limited by width, centred vertically.
    assert!(
        page_content(&doc, 1).contains("841.89 0 0 420.945 0 87.1655 cm"),
        "{}",
        page_content(&doc, 1)
    );
    // EXIF 6: stored 600x300, shown 300x600, fitted into A4 portrait and turned a quarter.
    let rotated = page_content(&doc, 3);
    assert!(
        rotated.contains("0 -841.89 420.945 0 87.1655 841.89 cm"),
        "{rotated}"
    );
}

#[test]
fn append_of_unsupported_image_should_name_the_source() {
    let result = append(
        &pdf(&pages(1)),
        &[
            AppendSource::Pdf(pdf(&pages(1))),
            AppendSource::Image(b"BM....".to_vec()),
        ],
    );
    match result {
        Err(EngineError::AppendSource { index: 1, error }) => {
            assert!(matches!(*error, EngineError::UnsupportedImage(_)))
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn edits_after_append_should_reach_appended_pages() {
    let appended = append(&pdf(&pages(1)), &[AppendSource::Pdf(pdf(&pages(2)))]).expect("append");
    let out = apply_edits(
        &appended,
        &[
            text(2, &["last"], 10.0, 10.0),
            EditOp::DeletePage { page_index: 0 },
        ],
    )
    .expect("apply");
    let doc = load(&out);
    assert_eq!(page_ids(&doc).len(), 2);
    assert!(page_content(&doc, 1).contains("/TantouF1"));
}

#[test]
fn winansi_check_should_accept_spanish_and_reject_cjk() {
    assert!(is_winansi_encodable("¿Qué tal? ¡Sí, señor! — 100 € “ok”"));
    assert!(!is_winansi_encodable("令和8年"));
}

#[test]
fn appended_pages_should_drop_links_into_the_source_structure_tree() {
    let mut source = fixture(&pages(1));
    let page = page_ids(&source)[0];
    let annot = source.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Link", "Rect" => vec![0.into(), 0.into(), 10.into(), 10.into()],
        "StructParent" => 1, "P" => page,
    });
    let source_page = source.get_dictionary_mut(page).expect("page");
    source_page.set("StructParents", 0);
    source_page.set("Annots", vec![Object::Reference(annot)]);
    let out = append(&pdf(&pages(1)), &[AppendSource::Pdf(save(&mut source))]).expect("append");
    let doc = load(&out);
    let appended = page_dict(&doc, 1);
    assert!(!appended.has(b"StructParents"));
    let annot_id = appended
        .get(b"Annots")
        .and_then(Object::as_array)
        .expect("annots")[0]
        .as_reference()
        .expect("ref");
    let annot = doc.get_dictionary(annot_id).expect("annot");
    assert!(!annot.has(b"StructParent"));
    assert_eq!(
        annot.get(b"P").and_then(Object::as_reference).ok(),
        Some(page_ids(&doc)[1]),
        "/P follows the page"
    );
}

#[test]
fn soft_masked_images_should_give_the_page_an_rgb_blending_space() {
    let name = |dict: &Dictionary, key: &[u8]| -> Vec<u8> {
        dict.get(key)
            .and_then(Object::as_name)
            .map(<[u8]>::to_vec)
            .unwrap_or_default()
    };
    let group = |doc: &Document, index: usize| -> Option<Dictionary> {
        page_dict(doc, index)
            .get(b"Group")
            .and_then(Object::as_dict)
            .ok()
            .cloned()
    };

    // Transparent stamp on a page without a group: RGB blending space added.
    let out = apply_edits(
        &pdf(&pages(2)),
        &[image(0, [120.0, 0.0, 0.0, 60.0, 400.0, 80.0])],
    )
    .expect("apply");
    let doc = load(&out);
    let added = group(&doc, 0).expect("group");
    assert_eq!(name(&added, b"S"), b"Transparency");
    assert_eq!(name(&added, b"CS"), b"DeviceRGB");
    assert!(group(&doc, 1).is_none(), "untouched page gets no group");

    // A page group that is already there is left alone.
    let mut doc = fixture(&pages(1));
    let page = page_ids(&doc)[0];
    doc.get_dictionary_mut(page).expect("page").set(
        "Group",
        dictionary! { "S" => "Transparency", "CS" => "DeviceCMYK" },
    );
    let doc = load(&apply_edits(&save(&mut doc), &[image(0, IDENTITY)]).expect("apply"));
    assert_eq!(name(&group(&doc, 0).expect("group"), b"CS"), b"DeviceCMYK");

    // Opaque images need no group; appended image pages follow the same rule.
    let opaque = encode_png(
        4,
        4,
        png::ColorType::Rgb,
        png::BitDepth::Eight,
        &[9; 4 * 4 * 3],
        None,
    );
    let stamp = EditOp::Image(ImageStamp {
        page_index: 0,
        matrix: IDENTITY,
        png: opaque.clone(),
    });
    let doc = load(&apply_edits(&pdf(&pages(1)), &[stamp]).expect("apply"));
    assert!(group(&doc, 0).is_none());
    let sources = [
        AppendSource::Image(signature_png()),
        AppendSource::Image(opaque),
    ];
    let doc = load(&append(&pdf(&pages(1)), &sources).expect("append"));
    assert_eq!(name(&group(&doc, 1).expect("group"), b"CS"), b"DeviceRGB");
    assert!(group(&doc, 2).is_none());
}

#[test]
fn references_to_undefined_objects_should_be_written_as_null_objects() {
    let mut doc = fixture(&pages(1));
    let catalog = doc
        .trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .expect("root");
    let free = doc.add_object(Object::Null);
    doc.objects.remove(&free);
    doc.add_object(dictionary! {}); // a later object keeps `free` inside the numbering
    doc.get_dictionary_mut(catalog)
        .expect("catalog")
        .set("Outlines", Object::Reference(free));
    let input = save(&mut doc);
    assert!(load(&input).get_object(free).is_err(), "fixture: undefined");
    let out = apply_edits(&input, &[]).expect("apply");
    assert!(matches!(load(&out).get_object(free), Ok(Object::Null)));
}

const PASSWORD: &str = "kuro123";
const OWNER_PASSWORD: &str = "kuro-owner";
/// Made with PyMuPDF: three pages, user password `kuro123`, owner password
/// `kuro-owner` (the app's earlier name), print/copy/accessibility permissions only.
const USER_PASSWORD_FIXTURES: [(&str, &[u8]); 3] = [
    ("RC4-128", include_bytes!("../tests/fixtures/rc4_128.pdf")),
    ("AES-128", include_bytes!("../tests/fixtures/aes_128.pdf")),
    ("AES-256", include_bytes!("../tests/fixtures/aes_256.pdf")),
];
/// Same, AES-128 with an empty user password (owner password only).
const OWNER_ONLY_FIXTURE: &[u8] = include_bytes!("../tests/fixtures/owner_only.pdf");

/// Encryption parameters, file key and `/ID` of a document opened with `password`.
fn encryption_summary(pdf: &[u8], password: &str) -> String {
    // Through the engine's loader: lopdf alone can't read a direct /Encrypt.
    let doc = crate::document::load_with_password(pdf, Some(password)).expect("load with password");
    let state = doc.encryption_state.as_ref().expect("was encrypted");
    format!(
        "V{} R{} len {:?} meta {} perms {:?} O {:?} U {:?} OE {:?} UE {:?} Perms {:?} key {:?} stm {:?} str {:?} ID {:?}",
        state.version(),
        state.revision(),
        state.key_length(),
        state.encrypt_metadata(),
        state.permissions(),
        state.owner_value(),
        state.user_value(),
        state.owner_encrypted(),
        state.user_encrypted(),
        state.permission_encrypted(),
        state.file_encryption_key(),
        state.default_stream_filter(),
        state.default_string_filter(),
        doc.trailer.get(b"ID").ok(),
    )
}

fn open_with_password(pdf: &[u8]) -> Document {
    Document::load_mem_with_options(pdf, lopdf::LoadOptions::with_password(PASSWORD))
        .expect("opens with the password")
}

#[test]
fn user_password_pdfs_should_be_edited_and_keep_the_same_encryption() {
    for (name, input) in USER_PASSWORD_FIXTURES {
        for wrong in [None, Some(""), Some("wrong")] {
            assert!(
                matches!(
                    apply_edits_with_password(input, &[], wrong),
                    Err(EngineError::Encrypted)
                ),
                "{name} {wrong:?}"
            );
            assert!(
                matches!(
                    append_with_password(input, &[], wrong),
                    Err(EngineError::Encrypted)
                ),
                "{name} {wrong:?}"
            );
        }

        let ops = [
            text(0, &["Tantou stamp"], 72.0, 700.0),
            image(0, [120.0, 0.0, 0.0, 60.0, 72.0, 600.0]),
            EditOp::Rotate {
                page_index: 1,
                degrees: 90,
            },
            EditOp::DeletePage { page_index: 2 },
        ];
        let out = apply_edits_with_password(input, &ops, Some(PASSWORD)).expect(name);
        assert!(
            matches!(page_count(&out), Err(EngineError::Encrypted)),
            "{name}: output must still need the password"
        );
        assert!(matches!(
            apply_edits_with_password(&out, &[], Some("wrong")),
            Err(EngineError::Encrypted)
        ));
        assert_eq!(
            encryption_summary(&out, PASSWORD),
            encryption_summary(input, PASSWORD),
            "{name}: same algorithm, key, permissions and /ID"
        );
        let doc = open_with_password(&out);
        assert_eq!(page_ids(&doc).len(), 2, "{name}");
        let content = page_content(&doc, 0);
        assert!(content.contains("<54616E746F75207374616D70> Tj"), "{name}");
        assert!(content.contains("/TantouIm1 Do"), "{name}");
        assert_eq!(
            page_dict(&doc, 1)
                .get(b"Rotate")
                .and_then(Object::as_i64)
                .ok(),
            Some(90),
            "{name}"
        );

        // The owner password opens it too, and the output can be edited again.
        let again = apply_edits_with_password(
            &out,
            &[text(1, &["Second"], 72.0, 650.0)],
            Some(OWNER_PASSWORD),
        )
        .expect(name);
        assert!(page_content(&open_with_password(&again), 1).contains("<5365636F6E64> Tj"));

        let appended =
            append_with_password(input, &[AppendSource::Pdf(pdf(&pages(2)))], Some(PASSWORD))
                .expect(name);
        assert!(matches!(page_count(&appended), Err(EngineError::Encrypted)));
        assert_eq!(
            encryption_summary(&appended, PASSWORD),
            encryption_summary(input, PASSWORD)
        );
        let doc = open_with_password(&appended);
        assert_eq!(page_ids(&doc).len(), 5, "{name}");
        assert!(page_content(&doc, 4).contains("(Page 2)"), "{name}");
    }
}

#[test]
fn owner_only_fixture_should_keep_its_encryption_and_permissions() {
    let out = apply_edits(
        OWNER_ONLY_FIXTURE,
        &[text(0, &["Tantou stamp"], 72.0, 700.0)],
    )
    .expect("apply");
    assert_eq!(page_count(&out).expect("opens without password"), 3);
    assert_eq!(
        encryption_summary(&out, ""),
        encryption_summary(OWNER_ONLY_FIXTURE, "")
    );
    assert!(page_content(&load(&out), 0).contains("<54616E746F75207374616D70> Tj"));
    let with_password = apply_edits_with_password(OWNER_ONLY_FIXTURE, &[], Some(OWNER_PASSWORD))
        .expect("owner password accepted");
    assert_eq!(page_count(&with_password).expect("count"), 3);
}

#[test]
fn password_should_be_ignored_for_unencrypted_pdfs() {
    let input = pdf(&pages(2));
    let ops = [text(0, &["Plain"], 10.0, 10.0)];
    assert_eq!(
        apply_edits_with_password(&input, &ops, Some("anything")).expect("apply"),
        apply_edits(&input, &ops).expect("apply")
    );
    let sources = [AppendSource::Pdf(pdf(&pages(1)))];
    assert_eq!(
        append_with_password(&input, &sources, Some("anything")).expect("append"),
        append(&input, &sources).expect("append")
    );
}

fn media_box(page: &Dictionary) -> Vec<f64> {
    page.get(b"MediaBox")
        .and_then(Object::as_array)
        .expect("own media box")
        .iter()
        .map(|n| {
            n.as_float()
                .map(f64::from)
                .or_else(|_| n.as_i64().map(|v| v as f64))
                .expect("number")
        })
        .collect()
}

#[test]
fn insert_at_start_should_put_source_pages_first_in_their_order() {
    let source = Fixture {
        pages: 3,
        prefix: Some("% source\n"),
        ..Fixture::default()
    };
    let out = insert_with_password(
        &pdf(&pages(2)),
        &[AppendSource::Pdf(pdf(&source))],
        InsertAt::Start,
        None,
    )
    .expect("insert");
    let doc = load(&out);
    let summary: Vec<(bool, bool)> = (0..5)
        .map(|i| {
            let content = page_content(&doc, i);
            let expected = if i < 3 { i + 1 } else { i - 2 };
            (
                content.contains("% source"),
                content.contains(&format!("(Page {expected})")),
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            (true, true),
            (true, true),
            (true, true),
            (false, true),
            (false, true)
        ]
    );
}

#[test]
fn insert_at_start_should_keep_several_sources_in_order() {
    let png = encode_png(
        40,
        20,
        png::ColorType::Rgb,
        png::BitDepth::Eight,
        &[200; 40 * 20 * 3],
        None,
    );
    let out = insert_with_password(
        &pdf(&pages(1)),
        &[AppendSource::Image(png), AppendSource::BlankPage],
        InsertAt::Start,
        None,
    )
    .expect("insert");
    let doc = load(&out);
    let shapes: Vec<Vec<f64>> = (0..2).map(|i| media_box(page_dict(&doc, i))).collect();
    // Landscape A4 image page, then the blank page shaped like the old first page.
    assert_eq!(
        shapes[0].iter().map(|v| v.round()).collect::<Vec<_>>(),
        vec![0.0, 0.0, 842.0, 595.0]
    );
    assert_eq!(shapes[1], vec![0.0, 0.0, 595.0, 842.0]);
    assert!(page_content(&doc, 2).contains("(Page 1)"));
}

#[test]
fn blank_page_at_end_should_copy_the_last_page_shape_and_rotation() {
    let base = Fixture {
        pages: 2,
        media_box: Some([10, 20, 410, 620]),
        rotate: Some(90),
        ..Fixture::default()
    };
    let out = insert_with_password(&pdf(&base), &[AppendSource::BlankPage], InsertAt::End, None)
        .expect("insert");
    let doc = load(&out);
    assert_eq!(page_count(&out).expect("count"), 3);
    let blank = page_dict(&doc, 2);
    assert_eq!(
        (
            media_box(blank),
            blank.get(b"Rotate").and_then(Object::as_i64).ok(),
            page_content(&doc, 2),
        ),
        (vec![10.0, 20.0, 410.0, 620.0], Some(90), String::new())
    );
}

#[test]
fn blank_page_at_start_should_copy_the_first_page_and_resolve_references() {
    let mut base = fixture(&pages(2));
    let shape = base.add_object(Object::Array(
        [0, 0, 300, 400].map(Object::Integer).to_vec(),
    ));
    let first = page_ids(&base)[0];
    base.get_dictionary_mut(first)
        .expect("first page")
        .set("MediaBox", shape);
    let out = insert_with_password(
        &save(&mut base),
        &[AppendSource::BlankPage],
        InsertAt::Start,
        None,
    )
    .expect("insert");
    let doc = load(&out);
    assert_eq!(
        (
            media_box(page_dict(&doc, 0)),
            page_content(&doc, 1).contains("(Page 1)")
        ),
        (vec![0.0, 0.0, 300.0, 400.0], true)
    );
}

#[test]
fn insert_after_a_page_should_put_the_pages_right_behind_it() {
    let source = Fixture {
        pages: 2,
        prefix: Some("% source\n"),
        ..Fixture::default()
    };
    let out = insert_with_password(
        &pdf(&pages(3)),
        &[AppendSource::Pdf(pdf(&source)), AppendSource::BlankPage],
        InsertAt::After(0),
        None,
    )
    .expect("insert");
    let doc = load(&out);
    let texts: Vec<bool> = (0..6)
        .map(|i| page_content(&doc, i).contains("(Page 2)"))
        .collect();
    assert_eq!(
        (page_count(&out).expect("count"), texts),
        (6, vec![false, false, true, false, true, false])
    );
}

#[test]
fn insert_after_the_last_page_should_add_at_the_end() {
    let out = insert_with_password(
        &pdf(&pages(2)),
        &[AppendSource::BlankPage],
        InsertAt::After(1),
        None,
    )
    .expect("insert");
    assert_eq!(page_content(&load(&out), 2), String::new());
}

#[test]
fn text_should_be_stamped_on_a_blank_page() {
    let out = insert_with_password(
        &pdf(&pages(1)),
        &[AppendSource::BlankPage],
        InsertAt::End,
        None,
    )
    .expect("insert");
    let stamped = apply_edits(&out, &[text(1, &["Hello"], 72.0, 700.0)]).expect("stamp");
    assert!(page_content(&load(&stamped), 1).contains("<48656C6C6F> Tj"));
}

#[test]
fn append_should_still_add_pages_at_the_end() {
    let source = Fixture {
        pages: 1,
        prefix: Some("% source\n"),
        ..Fixture::default()
    };
    let out = append(&pdf(&pages(2)), &[AppendSource::Pdf(pdf(&source))]).expect("append");
    let doc = load(&out);
    assert!(
        page_content(&doc, 2).contains("% source") && !page_content(&doc, 0).contains("% source")
    );
}

fn highlight(page_index: u32) -> EditOp {
    EditOp::Highlight(crate::HighlightStamp {
        page_index,
        quads: vec![[72.0, 712.0, 300.0, 712.0, 72.0, 698.0, 300.0, 698.0]],
        color: [1.0, 0.9, 0.0],
    })
}

fn page_annots(doc: &Document, index: usize) -> Vec<ObjectId> {
    page_dict(doc, index)
        .get(b"Annots")
        .and_then(Object::as_array)
        .map(|a| a.iter().filter_map(|o| o.as_reference().ok()).collect())
        .unwrap_or_default()
}

fn colour_of(doc: &Document, id: ObjectId) -> Vec<f32> {
    doc.get_dictionary(id)
        .and_then(|d| d.get(b"C"))
        .and_then(Object::as_array)
        .map(|a| a.iter().filter_map(|o| o.as_float().ok()).collect())
        .unwrap_or_default()
}

#[test]
fn highlight_should_add_a_highlight_annotation_with_quads_colour_and_appearance() {
    let out = apply_edits(&pdf(&pages(1)), &[highlight(0)]).expect("apply");
    let doc = load(&out);
    let annots = page_annots(&doc, 0);
    assert_eq!(annots.len(), 1);
    let dict = doc.get_dictionary(annots[0]).expect("annot");
    assert_eq!(
        dict.get(b"Subtype").and_then(Object::as_name).ok(),
        Some(&b"Highlight"[..])
    );
    assert_eq!(
        dict.get(b"QuadPoints")
            .and_then(Object::as_array)
            .map(Vec::len)
            .ok(),
        Some(8)
    );
    assert_eq!(colour_of(&doc, annots[0]), vec![1.0, 0.9, 0.0]);
    let appearance = dict
        .get(b"AP")
        .and_then(Object::as_dict)
        .and_then(|ap| ap.get(b"N"))
        .and_then(Object::as_reference)
        .expect("appearance");
    let mut stream = doc
        .get_object(appearance)
        .and_then(Object::as_stream)
        .expect("stream")
        .clone();
    let _ = stream.decompress();
    let ops = String::from_utf8_lossy(&stream.content).into_owned();
    assert!(ops.contains("/TantouMultiply gs"), "{ops}");
    assert!(
        ops.contains("72 712 m 300 712 l 300 698 l 72 698 l h"),
        "{ops}"
    );
}

#[test]
fn recolor_annotation_should_change_the_colour_of_a_saved_highlight() {
    let first = apply_edits(&pdf(&pages(1)), &[highlight(0)]).expect("apply");
    let id = page_annots(&load(&first), 0)[0];
    let op = EditOp::RecolorAnnotation {
        page_index: 0,
        annotation: [id.0, u32::from(id.1)],
        color: [0.2, 0.8, 0.4],
    };
    let out = apply_edits(&first, &[op]).expect("recolour");
    let doc = load(&out);
    assert_eq!(colour_of(&doc, id), vec![0.2, 0.8, 0.4]);
}

#[test]
fn remove_annotation_should_take_the_highlight_off_the_page() {
    let first = apply_edits(&pdf(&pages(1)), &[highlight(0)]).expect("apply");
    let id = page_annots(&load(&first), 0)[0];
    let op = EditOp::RemoveAnnotation {
        page_index: 0,
        annotation: [id.0, u32::from(id.1)],
    };
    let out = apply_edits(&first, &[op]).expect("remove");
    assert!(page_annots(&load(&out), 0).is_empty());
}

#[test]
fn annotation_ops_should_refuse_an_annotation_from_another_page() {
    let first = apply_edits(&pdf(&pages(2)), &[highlight(0)]).expect("apply");
    let id = page_annots(&load(&first), 0)[0];
    let op = EditOp::RemoveAnnotation {
        page_index: 1,
        annotation: [id.0, u32::from(id.1)],
    };
    assert!(apply_edits(&first, &[op]).is_err());
}

#[test]
fn highlight_op_should_parse_from_the_front_end_json() {
    let json = r#"{"kind":"highlight","pageIndex":0,"quads":[[1,2,3,4,5,6,7,8]],"color":[1,1,0]}"#;
    assert!(matches!(
        serde_json::from_str::<EditOp>(json),
        Ok(EditOp::Highlight(_))
    ));
    let json = r#"{"kind":"recolorAnnotation","pageIndex":0,"annotation":[12,0],"color":[1,1,0]}"#;
    assert!(matches!(
        serde_json::from_str::<EditOp>(json),
        Ok(EditOp::RecolorAnnotation { .. })
    ));
}

// ---- Replacing text already on a page ----

fn replace(page_index: Option<u32>, find: &str, replace: &str) -> EditOp {
    EditOp::ReplaceText {
        page_index,
        find: find.into(),
        replace: replace.into(),
        font: None,
    }
}

/// Page 1 of a one-page fixture, with its content replaced by `content`
/// and the font `/F2` added.
fn with_font(font: Dictionary, extra: Vec<(ObjectId, Object)>, content: &str) -> Vec<u8> {
    let mut doc = fixture(&pages(1));
    for (id, object) in extra {
        doc.objects.insert(id, object);
    }
    let font_id = doc.add_object(font);
    let stream = doc.add_object(Stream::new(Dictionary::new(), content.as_bytes().to_vec()));
    let page = page_ids(&doc)[0];
    let dict = doc.get_dictionary_mut(page).expect("page");
    dict.set("Contents", stream);
    let resources = dict
        .get_mut(b"Resources")
        .and_then(Object::as_dict_mut)
        .expect("resources");
    resources
        .get_mut(b"Font")
        .and_then(Object::as_dict_mut)
        .expect("fonts")
        .set("F2", font_id);
    save(&mut doc)
}

/// The strings shown by the text operators of page 1, in order.
fn shown_strings(bytes: &[u8]) -> Vec<Vec<u8>> {
    let doc = load(bytes);
    let mut out = Vec::new();
    for id in doc.get_page_contents(page_ids(&doc)[0]) {
        let data = doc
            .get_object(id)
            .and_then(Object::as_stream)
            .and_then(|s| s.get_plain_content())
            .expect("content");
        for op in lopdf::content::Content::decode(&data)
            .expect("decode")
            .operations
        {
            for operand in op.operands {
                match operand {
                    Object::String(s, _) => out.push(s),
                    Object::Array(items) => out.extend(
                        items
                            .into_iter()
                            .filter_map(|i| i.as_str().ok().map(<[u8]>::to_vec)),
                    ),
                    _ => {}
                }
            }
        }
    }
    out
}

#[test]
fn replace_text_should_change_only_the_named_page() {
    let out = apply_edits(&pdf(&pages(2)), &[replace(Some(0), "Page", "Sheet")]).expect("replace");
    let doc = load(&out);
    assert!(
        page_content(&doc, 0).contains("(Sheet 1)"),
        "{}",
        page_content(&doc, 0)
    );
    assert!(page_content(&doc, 1).contains("(Page 2)"));
}

#[test]
fn replace_text_without_page_should_change_every_page() {
    let out = apply_edits(&pdf(&pages(2)), &[replace(None, "Page", "p.")]).expect("replace");
    let doc = load(&out);
    assert!(page_content(&doc, 0).contains("(p. 1)") && page_content(&doc, 1).contains("(p. 2)"));
}

#[test]
fn replace_text_should_join_a_word_split_by_kerning() {
    let font = dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" };
    let out = apply_edits(
        &with_font(
            font,
            vec![],
            "BT /F2 20 Tf 72 700 Td [(Ku) -20 (ro PDF) 50 (test)] TJ ET",
        ),
        &[replace(Some(0), "Kuro", "Kira")],
    )
    .expect("replace");
    assert_eq!(
        shown_strings(&out),
        vec![b"Kira PDF".to_vec(), b"test".to_vec()]
    );
}

#[test]
fn replace_text_should_fail_plainly_when_the_text_is_missing() {
    let error = apply_edits(&pdf(&pages(1)), &[replace(Some(0), "Nowhere", "x")])
        .expect_err("nothing to replace");
    assert_eq!(error.code(), "textNotReplaced");
    assert!(error.to_string().contains("wasn't found"), "{error}");
}

#[test]
fn replace_text_should_refuse_letters_an_embedded_subset_lacks() {
    // A subset holding K, u, r and o only (codes 75, 117, 114, 111).
    let mut widths = vec![Object::Integer(0); 96];
    for code in [75usize, 117, 114, 111] {
        widths[code - 32] = Object::Integer(500);
    }
    let file = (
        ObjectId::from((900, 0)),
        Object::Stream(Stream::new(Dictionary::new(), vec![0; 4])),
    );
    let descriptor = (
        ObjectId::from((901, 0)),
        Object::Dictionary(
            dictionary! { "Type" => "FontDescriptor", "FontName" => "ABCDEF+Arial", "FontFile2" => Object::Reference((900, 0)) },
        ),
    );
    let font = dictionary! {
        "Type" => "Font", "Subtype" => "TrueType", "BaseFont" => "ABCDEF+Arial", "Encoding" => "WinAnsiEncoding",
        "FirstChar" => 32, "LastChar" => 127, "Widths" => widths, "FontDescriptor" => Object::Reference((901, 0)),
    };
    let bytes = with_font(
        font,
        vec![file, descriptor],
        "BT /F2 20 Tf 72 700 Td (Kuro) Tj ET",
    );
    let error =
        apply_edits(&bytes, &[replace(Some(0), "Kuro", "Kira")]).expect_err("missing glyphs");
    assert!(
        error.to_string().contains("doesn't have all the letters"),
        "{error}"
    );
    // Letters the subset has are fine.
    let out = apply_edits(&bytes, &[replace(Some(0), "Kuro", "Kour")]).expect("same letters");
    assert_eq!(shown_strings(&out), vec![b"Kour".to_vec()]);
}

#[test]
fn replace_text_should_reencode_two_byte_identity_fonts() {
    let cmap = "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n6 beginbfchar\n<0001> <004B>\n<0002> <0075>\n<0003> <0072>\n<0004> <006F>\n<0005> <0069>\n<0006> <0061>\nendbfchar\nendcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n";
    let to_unicode = (
        ObjectId::from((900, 0)),
        Object::Stream(Stream::new(Dictionary::new(), cmap.as_bytes().to_vec())),
    );
    let font = dictionary! {
        "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "ABCDEF+Meiryo", "Encoding" => "Identity-H",
        "ToUnicode" => Object::Reference((900, 0)),
    };
    let out = apply_edits(
        &with_font(
            font,
            vec![to_unicode],
            "BT /F2 20 Tf 72 700 Td <0001000200030004> Tj ET",
        ),
        &[replace(Some(0), "Kuro", "Kira")],
    )
    .expect("replace");
    assert_eq!(shown_strings(&out), vec![vec![0, 1, 0, 5, 0, 3, 0, 6]]);
}

// ---- Embedded fonts ----

/// A Windows font, when this machine has it (the tests skip otherwise).
fn system_font(file: &str, index: u32) -> Option<FontFile> {
    let path = format!("C:\\Windows\\Fonts\\{file}");
    std::path::Path::new(&path).is_file().then_some(FontFile {
        path,
        index,
        variations: Vec::new(),
    })
}

fn text_in(font: FontFile, line: &str) -> EditOp {
    EditOp::Text(TextStamp {
        page_index: 0,
        matrix: [1.0, 0.0, 0.0, 1.0, 72.0, 600.0],
        font_size: 14.0,
        line_height: 16.0,
        color: [0.0, 0.0, 0.0],
        lines: vec![line.into()],
        font: Some(font),
    })
}

fn extracted(bytes: &[u8]) -> String {
    load(bytes).extract_text(&[1]).expect("text")
}

#[test]
fn text_in_an_embedded_font_should_extract_back() {
    for (file, index, line) in [
        ("arial.ttf", 0, "Hello, Tantou"),
        ("msgothic.ttc", 0, "年末調整のお知らせ"),
        ("NotoSansJP-VF.ttf", 0, "日本語テキスト"),
    ] {
        let Some(font) = system_font(file, index) else {
            continue;
        };
        let out = apply_edits(&pdf(&pages(1)), &[text_in(font, line)]).expect(file);
        let text = extracted(&out);
        assert!(text.contains(line), "{file}: {text:?}");
        let doc = load(&out);
        let type0 = doc
            .objects
            .values()
            .filter_map(|o| o.as_dict().ok())
            .find(|d| d.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Type0"))
            .expect("a Type0 font");
        assert_eq!(
            type0.get(b"Encoding").and_then(Object::as_name).ok(),
            Some(&b"Identity-H"[..])
        );
    }
}

#[test]
fn a_subset_should_be_much_smaller_than_the_font() {
    let Some(font) = system_font("msgothic.ttc", 0) else {
        return;
    };
    let size = std::fs::metadata(&font.path).expect("font").len();
    let out = apply_edits(&pdf(&pages(1)), &[text_in(font, "年末調整")]).expect("stamp");
    assert!((out.len() as u64) < size / 20, "{} of {size}", out.len());
}

#[test]
fn a_letter_the_font_lacks_should_be_named() {
    let Some(font) = system_font("arial.ttf", 0) else {
        return;
    };
    let error =
        apply_edits(&pdf(&pages(1)), &[text_in(font, "漢")]).expect_err("arial has no kanji");
    assert_eq!(error.code(), "characterNotInFont");
    assert!(error.to_string().contains('漢'), "{error}");
}

#[test]
fn replace_text_with_a_font_should_redraw_the_words_and_keep_the_rest_in_place() {
    let Some(font) = system_font("arial.ttf", 0) else {
        return;
    };
    let op = EditOp::ReplaceText {
        page_index: Some(0),
        find: "Page".into(),
        replace: "Seite".into(),
        font: Some(font),
    };
    let out = apply_edits(&pdf(&pages(1)), &[op]).expect("redraw");
    let text = extracted(&out);
    assert!(text.contains("Seite") && !text.contains("Page"), "{text:?}");
    // The old word became a gap of four Courier letters (4 × 600).
    let content = page_content(&load(&out), 0);
    assert!(content.contains("[-2400.0( 1)] TJ"), "{content}");
}

#[test]
fn a_variable_font_should_embed_the_weight_asked_for() {
    let Some(mut font) = system_font("NotoSansJP-VF.ttf", 0) else {
        return;
    };
    font.variations = vec![("wght".into(), 700.0)];
    let out = apply_edits(&pdf(&pages(1)), &[text_in(font, "太字のテキスト")]).expect("bold");
    assert!(extracted(&out).contains("太字のテキスト"));
    let doc = load(&out);
    let named = doc
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .any(|d| {
            d.get(b"BaseFont")
                .and_then(Object::as_name)
                .is_ok_and(|n| String::from_utf8_lossy(n).ends_with("-wght700"))
        });
    assert!(named, "the font name should carry the weight");
}

#[test]
fn images_should_be_listed_where_they_are_drawn_and_removed() {
    let with_image = apply_edits(
        &pdf(&pages(2)),
        &[image(1, [200.0, 0.0, 0.0, 100.0, 50.0, 60.0])],
    )
    .expect("image");
    let found = inventory(&with_image, None, None)
        .expect("inventory")
        .images;
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].page_index, found[0].rect),
        (1, [50.0, 60.0, 250.0, 160.0])
    );
    let removed = apply_edits(
        &with_image,
        &[EditOp::RemoveImage {
            page_index: 1,
            index: 0,
        }],
    )
    .expect("remove");
    assert!(inventory(&removed, None, None)
        .expect("inventory")
        .images
        .is_empty());
}

#[test]
fn removing_a_missing_image_should_say_how_many_there_are() {
    let error = apply_edits(
        &pdf(&pages(1)),
        &[EditOp::RemoveImage {
            page_index: 0,
            index: 0,
        }],
    )
    .unwrap_err();
    assert_eq!(error.code(), "nothingToChange");
}

fn red_text() -> Vec<u8> {
    pdf(&Fixture {
        pages: 1,
        prefix: Some("1 0 0 rg "),
        ..Fixture::default()
    })
}

#[test]
fn colours_should_be_listed_with_their_text() {
    let colors = inventory(&red_text(), Some(0), None)
        .expect("inventory")
        .colors;
    assert_eq!(colors[0].color, "#ff0000");
    assert_eq!((colors[0].text, colors[0].fill), (1, 1));
}

#[test]
fn swapping_a_colour_should_repaint_it() {
    let op = EditOp::SwapColor {
        page_index: None,
        from: [1.0, 0.0, 0.0],
        to: [0.0, 0.0, 1.0],
        tolerance: None,
        target: ColorTarget::All,
    };
    let out = apply_edits(&red_text(), &[op]).expect("swap");
    let colors = inventory(&out, None, None).expect("inventory").colors;
    assert!(colors.iter().any(|c| c.color == "#0000ff" && c.text == 1));
    assert!(!colors.iter().any(|c| c.color == "#ff0000"));
}

#[test]
fn swapping_black_should_also_repaint_text_with_no_colour_set() {
    let op = EditOp::SwapColor {
        page_index: Some(0),
        from: [0.0, 0.0, 0.0],
        to: [0.0, 0.5, 0.0],
        tolerance: None,
        target: ColorTarget::Fill,
    };
    let out = apply_edits(&pdf(&pages(1)), &[op]).expect("swap");
    let colors = inventory(&out, None, None).expect("inventory").colors;
    assert_eq!(colors[0].color, "#008000");
}

#[test]
fn swapping_a_colour_nothing_uses_should_fail() {
    let op = EditOp::SwapColor {
        page_index: None,
        from: [0.2, 0.4, 0.6],
        to: [0.0, 0.0, 1.0],
        tolerance: None,
        target: ColorTarget::All,
    };
    assert_eq!(
        apply_edits(&red_text(), &[op]).unwrap_err().code(),
        "nothingToChange"
    );
}

#[test]
fn a_page_background_should_be_painted_under_the_content() {
    let op = EditOp::PageBackground {
        page_index: Some(0),
        color: [1.0, 1.0, 0.8],
    };
    let out = apply_edits(&pdf(&pages(1)), &[op]).expect("background");
    let doc = load(&out);
    let content = page_content(&doc, 0);
    let fill = content.find("re f").expect("background fill");
    assert!(fill < content.find("Page 1").expect("text"), "{content}");
    assert!(content.contains("0 0 595 842 re"), "{content}");
}

#[test]
fn restyled_text_should_be_drawn_in_the_new_font_at_its_place() {
    let Some(font) = system_font("arial.ttf", 0) else {
        return;
    };
    let before = inventory(&pdf(&pages(1)), None, None)
        .expect("inventory")
        .fonts;
    assert_eq!(before[0].font, "Courier");
    let op = EditOp::RestyleText {
        page_index: None,
        only: None,
        font,
    };
    let out = apply_edits(&pdf(&pages(1)), &[op]).expect("restyle");
    assert!(extracted(&out).contains("Page 1"));
    let fonts = inventory(&out, None, None).expect("inventory").fonts;
    assert!(
        fonts.iter().any(|f| f.font.starts_with("ArialMT")),
        "{fonts:?}"
    );
}
