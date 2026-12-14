//! QA harness: writes engine outputs plus a JSON manifest for external checks.
//!
//! ```text
//! cargo run --release --example qa -- synthetic <out-dir> <fixtures-dir>
//! cargo run --release --example qa -- corpus <out-dir> <append-with.pdf> <file.pdf>...
//! cargo run --release --example qa -- perf <out-dir> <file.pdf>...
//! ```
//! `<fixtures-dir>` holds `rgb.jpg`, `gray.jpg`, `cmyk.jpg`, `exif6.jpg`.
//! Display coordinates in the manifest are PDF points from the top-left of
//! the page as shown (after `/Rotate` and the crop box), y down.

use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream, StringFormat};
use serde_json::{json, Value};
use tantou_engine::{
    append, append_with_password, apply_edits, apply_edits_with_password, page_count, AppendSource,
    EditOp, ImageStamp, TextStamp,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn main() -> Result<()> {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let mode = args
        .first()
        .and_then(|a| a.to_str())
        .unwrap_or_default()
        .to_string();
    let out = PathBuf::from(args.get(1).ok_or("missing out dir")?);
    fs::create_dir_all(&out)?;
    match mode.as_str() {
        "synthetic" => synthetic(&out, Path::new(args.get(2).ok_or("missing fixtures dir")?)),
        "corpus" => corpus(
            &out,
            Path::new(args.get(2).ok_or("missing append file")?),
            &args[3..],
        ),
        "perf" => perf(&out, &args[2..]),
        "variants" => variants(&out, Path::new(args.get(2).ok_or("missing file")?)),
        "encrypted" => encrypted(&out, &args[2..]),
        _ => Err("usage: qa synthetic|corpus|perf ...".into()),
    }
}

// ---------------------------------------------------------------- geometry

/// What the front end knows about a page: its visible box and rotation.
#[derive(Clone, Copy, Debug)]
struct Geometry {
    /// Effective crop box (else media box): x0, y0, x1, y1 in user space.
    view: [f64; 4],
    rotation: i64,
}

impl Geometry {
    /// Display point (top-left origin of the page as shown, y down) to user space.
    fn user(&self, dx: f64, dy: f64) -> (f64, f64) {
        let [x0, y0, x1, y1] = self.view;
        match self.rotation {
            90 => (x0 + dy, y0 + dx),
            180 => (x1 - dx, y0 + dy),
            270 => (x1 - dy, y1 - dx),
            _ => (x0 + dx, y1 - dy),
        }
    }

    /// Text matrix for upright text whose first baseline starts at display (dx, dy).
    fn text_matrix(&self, dx: f64, dy: f64) -> [f64; 6] {
        let origin = self.user(dx, dy);
        let right = self.user(dx + 1.0, dy);
        let up = self.user(dx, dy - 1.0);
        [
            right.0 - origin.0,
            right.1 - origin.1,
            up.0 - origin.0,
            up.1 - origin.1,
            origin.0,
            origin.1,
        ]
    }

    /// Image matrix for an upright image with display top-left (dx, dy) and size w x h.
    fn image_matrix(&self, dx: f64, dy: f64, w: f64, h: f64) -> [f64; 6] {
        let bottom_left = self.user(dx, dy + h);
        let bottom_right = self.user(dx + w, dy + h);
        let top_left = self.user(dx, dy);
        [
            bottom_right.0 - bottom_left.0,
            bottom_right.1 - bottom_left.1,
            top_left.0 - bottom_left.0,
            top_left.1 - bottom_left.1,
            bottom_left.0,
            bottom_left.1,
        ]
    }

    fn display_size(&self) -> (f64, f64) {
        let (w, h) = (self.view[2] - self.view[0], self.view[3] - self.view[1]);
        if self.rotation % 180 == 90 {
            (h, w)
        } else {
            (w, h)
        }
    }
}

fn inherited(doc: &Document, page: ObjectId, key: &[u8]) -> Option<Object> {
    let mut dict = doc.get_dictionary(page).ok()?;
    for _ in 0..64 {
        if let Ok(value) = dict.get(key) {
            return Some(doc.dereference(value).ok()?.1.clone());
        }
        dict = doc
            .get_dictionary(dict.get(b"Parent").ok()?.as_reference().ok()?)
            .ok()?;
    }
    None
}

fn rect(object: Option<Object>) -> Option<[f64; 4]> {
    let items = object?.as_array().ok()?.clone();
    let v: Vec<f64> = items.iter().filter_map(|o| o.as_float_f64().ok()).collect();
    (v.len() == 4).then(|| {
        [
            v[0].min(v[2]),
            v[1].min(v[3]),
            v[0].max(v[2]),
            v[1].max(v[3]),
        ]
    })
}

fn geometry(pdf: &[u8], index: usize) -> Result<Geometry> {
    let doc = Document::load_mem(pdf)?;
    let page = *doc.get_pages().values().nth(index).ok_or("page missing")?;
    let media = rect(inherited(&doc, page, b"MediaBox")).unwrap_or([0.0, 0.0, 612.0, 792.0]);
    let crop = rect(inherited(&doc, page, b"CropBox")).unwrap_or(media);
    // Like viewers: the visible area is the crop box clipped to the media box.
    let view = [
        crop[0].max(media[0]),
        crop[1].max(media[1]),
        crop[2].min(media[2]),
        crop[3].min(media[3]),
    ];
    let rotation = inherited(&doc, page, b"Rotate")
        .and_then(|o| o.as_float_f64().ok())
        .map_or(0, |r| ((r / 90.0).round() as i64 * 90).rem_euclid(360));
    Ok(Geometry { view, rotation })
}

// ---------------------------------------------------------------- fixtures

/// A transparent "signature": a thick blue scribble on a fully transparent background.
fn signature_png(width: u32, height: u32) -> Result<Vec<u8>> {
    let mut data = vec![0u8; (width * height * 4) as usize];
    for x in 0..width {
        let t = f64::from(x) / f64::from(width);
        let yc = f64::from(height) * (0.5 + 0.3 * (t * 12.0).sin() * (1.0 - t * 0.5));
        for y in 0..height {
            let d = (f64::from(y) - yc).abs();
            if d < 4.0 {
                let i = ((y * width + x) * 4) as usize;
                let alpha = if d < 3.0 { 255 } else { 128 };
                data[i..i + 4].copy_from_slice(&[20, 40, 160, alpha]);
            }
        }
    }
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&data)?;
    }
    Ok(out)
}

struct PageSpec {
    media: [i64; 4],
    crop: Option<[i64; 4]>,
    rotate_on_page: Option<i64>,
    content: String,
}

/// Builds a PDF; `node_rotate` and `node_resources` go on the /Pages node (inherited).
fn build_pdf(
    pages: Vec<PageSpec>,
    node_rotate: Option<i64>,
    node_resources: bool,
) -> Result<Vec<u8>> {
    let mut doc = Document::with_version("1.6");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding",
    });
    let shared = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
    let mut kids = Vec::new();
    for spec in pages {
        let contents = doc.add_object(Stream::new(Dictionary::new(), spec.content.into_bytes()));
        let mut page = dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => contents,
            "MediaBox" => spec.media.map(Object::Integer).to_vec(),
        };
        if let Some(crop) = spec.crop {
            page.set("CropBox", crop.map(Object::Integer).to_vec());
        }
        if let Some(rotate) = spec.rotate_on_page {
            page.set("Rotate", rotate);
        }
        if !node_resources {
            page.set("Resources", shared);
        }
        kids.push(Object::Reference(doc.add_object(page)));
    }
    let count = kids.len() as i64;
    let mut node = dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count };
    if let Some(rotate) = node_rotate {
        node.set("Rotate", rotate);
    }
    if node_resources {
        node.set("Resources", shared);
    }
    doc.objects.insert(pages_id, Object::Dictionary(node));
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let id = Object::String(b"tantou-qa-fixture!".to_vec(), StringFormat::Hexadecimal);
    doc.trailer.set("ID", vec![id.clone(), id]);
    let mut out = Vec::new();
    doc.save_to(&mut out)?;
    Ok(out)
}

fn label(text: &str, x: i64, y: i64, size: i64) -> String {
    format!("BT /F1 {size} Tf {x} {y} Td ({text}) Tj ET\n")
}

/// Yellow rectangle where the signature goes; a dangling `cm` at the end
/// that would shift any stamp not isolated from the original content.
fn busy_content(title: &str, rect: (i64, i64, i64, i64)) -> String {
    let (x, y, w, h) = rect;
    format!(
        "1 1 0.6 rg {x} {y} {w} {h} re f 0 0 0 rg\n{}0.2 0 0 RG 4 w 30 30 m 565 30 l S\n1 0 0 1 37 -23 cm 2 0 0 2 0 0 cm\n",
        label(title, 72, 790, 18)
    )
}

fn text_op(page: u32, m: [f64; 6], size: f64, lines: &[&str]) -> EditOp {
    EditOp::Text(TextStamp {
        font: None,
        page_index: page,
        matrix: m,
        font_size: size,
        line_height: size * 1.25,
        color: [0.75, 0.05, 0.05],
        lines: lines.iter().map(|s| (*s).to_string()).collect(),
    })
}

fn image_op(page: u32, m: [f64; 6], png: &[u8]) -> EditOp {
    EditOp::Image(ImageStamp {
        page_index: page,
        matrix: m,
        png: png.to_vec(),
    })
}

fn encrypt_empty_user(pdf: &[u8]) -> Result<Vec<u8>> {
    let mut doc = Document::load_mem(pdf)?;
    let state = lopdf::EncryptionState::try_from(lopdf::EncryptionVersion::V2 {
        document: &doc,
        owner_password: "owner-only",
        user_password: "",
        key_length: 128,
        permissions: lopdf::Permissions::PRINTABLE,
    })?;
    doc.encrypt(&state)?;
    let mut out = Vec::new();
    doc.save_to(&mut out)?;
    Ok(out)
}

// ---------------------------------------------------------------- synthetic

/// Name, media box, crop box, `/Rotate` on the `/Pages` node, `/Rotate` on the page.
type Variant = (
    &'static str,
    [i64; 4],
    Option<[i64; 4]>,
    Option<i64>,
    Option<i64>,
);

fn synthetic(out: &Path, fixtures: &Path) -> Result<()> {
    let signature = signature_png(300, 120)?;
    fs::write(out.join("signature.png"), &signature)?;
    let spanish = [
        "Hola señor ñandú — ¿qué tal? ¡Sí!",
        "€100 “comillas” ‘simples’ • … ™ ©",
    ];
    let mut cases = Vec::new();

    // One page per rotation/box variant; the stamps are placed by display
    // coordinates exactly like the UI would.
    let variants: [Variant; 5] = [
        ("syn_rot0", [0, 0, 595, 842], None, None, None),
        (
            "syn_rot90_inherited",
            [0, 0, 595, 842],
            None,
            Some(90),
            None,
        ),
        ("syn_rot180", [0, 0, 595, 842], None, None, Some(180)),
        (
            "syn_rot270_offset_crop",
            [100, 200, 712, 992],
            Some([120, 230, 690, 960]),
            None,
            Some(270),
        ),
        (
            "syn_rot90_offset",
            [-50, -80, 545, 762],
            None,
            None,
            Some(90),
        ),
    ];
    for (name, media, crop, node_rotate, page_rotate) in variants {
        let content = busy_content(&format!("Original {name}"), (300, 40, 260, 140));
        let input = build_pdf(
            vec![PageSpec {
                media,
                crop,
                rotate_on_page: page_rotate,
                content,
            }],
            node_rotate,
            name.contains("inherited"),
        )?;
        fs::write(out.join(format!("{name}_input.pdf")), &input)?;
        let g = geometry(&input, 0)?;
        let (dw, dh) = g.display_size();
        let text_at = (50.0, 110.0);
        let sig_at = (dw - 260.0, dh - 140.0, 220.0, 88.0);
        let ops = vec![
            text_op(0, g.text_matrix(text_at.0, text_at.1), 14.0, &spanish),
            image_op(
                0,
                g.image_matrix(sig_at.0, sig_at.1, sig_at.2, sig_at.3),
                &signature,
            ),
            text_op(
                0,
                g.text_matrix(50.0, dh - 50.0),
                11.0,
                &["TANTOUQA bottom-left"],
            ),
        ];
        let output = apply_edits(&input, &ops)?;
        fs::write(out.join(format!("{name}.pdf")), &output)?;
        cases.push(json!({
            "file": format!("{name}.pdf"), "pages": 1,
            "rotation": [g.rotation], "display_size": [dw, dh],
            "texts": [
                {"page": 0, "text": "Hola", "display_baseline": [text_at.0, text_at.1]},
                {"page": 0, "text": "comillas", "display_baseline_line": 1},
                {"page": 0, "text": "TANTOUQA bottom-left", "display_baseline": [50.0, dh - 50.0]},
            ],
            "signature": {"page": 0, "display_rect": [sig_at.0, sig_at.1, sig_at.0 + sig_at.2, sig_at.1 + sig_at.3]},
        }));
    }

    // Rotate + delete + stamp on a later page.
    let four: Vec<PageSpec> = (1..=4)
        .map(|n| PageSpec {
            media: [0, 0, 595, 842],
            crop: None,
            rotate_on_page: None,
            content: label(&format!("Page {n} marker"), 72, 700, 24),
        })
        .collect();
    let input = build_pdf(four, None, true)?;
    let ops = vec![
        EditOp::Rotate {
            page_index: 0,
            degrees: 90,
        },
        EditOp::DeletePage { page_index: 2 },
        EditOp::Rotate {
            page_index: 1,
            degrees: -90,
        },
        text_op(
            2,
            [1.0, 0.0, 0.0, 1.0, 72.0, 600.0],
            20.0,
            &["TANTOUQA on old page four"],
        ),
    ];
    fs::write(out.join("syn_ops.pdf"), apply_edits(&input, &ops)?)?;
    cases.push(json!({
        "file": "syn_ops.pdf", "pages": 3, "rotation": [90, 270, 0],
        "page_texts": ["Page 1 marker", "Page 2 marker", "Page 4 marker"],
        "texts": [{"page": 2, "text": "TANTOUQA on old page four"}],
    }));

    // Append: PDF with inherited attributes, an encrypted PDF, and images.
    let base = build_pdf(
        (1..=2)
            .map(|n| PageSpec {
                media: [0, 0, 595, 842],
                crop: None,
                rotate_on_page: None,
                content: label(&format!("Base page {n}"), 72, 700, 24),
            })
            .collect(),
        None,
        false,
    )?;
    let rotated_source = build_pdf(
        (1..=3)
            .map(|n| PageSpec {
                media: [0, 0, 400, 600],
                crop: None,
                rotate_on_page: None,
                content: label(&format!("Source page {n}"), 40, 500, 24),
            })
            .collect(),
        Some(90),
        true,
    )?;
    let encrypted = encrypt_empty_user(&build_pdf(
        (1..=2)
            .map(|n| PageSpec {
                media: [0, 0, 595, 842],
                crop: None,
                rotate_on_page: None,
                content: label(&format!("Encrypted page {n}"), 72, 700, 24),
            })
            .collect(),
        None,
        true,
    )?)?;
    fs::write(out.join("encrypted_source.pdf"), &encrypted)?;
    let mut sources = vec![
        AppendSource::Pdf(rotated_source),
        AppendSource::Pdf(encrypted),
        AppendSource::Image(signature_png(600, 240)?),
    ];
    let mut image_names = vec!["signature.png"];
    for name in ["rgb.jpg", "gray.jpg", "cmyk.jpg", "exif6.jpg"] {
        sources.push(AppendSource::Image(fs::read(fixtures.join(name))?));
        image_names.push(name);
    }
    let appended = append(&base, &sources)?;
    fs::write(out.join("syn_append.pdf"), &appended)?;
    cases.push(json!({
        "file": "syn_append.pdf", "pages": 12,
        "rotation": [0, 0, 90, 90, 90, 0, 0, 0, 0, 0, 0, 0],
        "page_texts": ["Base page 1", "Base page 2", "Source page 1", "Source page 2", "Source page 3", "Encrypted page 1", "Encrypted page 2"],
        "image_pages": image_names,
    }));

    // Stamp the appended document again (pages that came from other files).
    let stamped = apply_edits(
        &appended,
        &[text_op(
            4,
            [0.0, 1.0, -1.0, 0.0, 300.0, 40.0],
            16.0,
            &["TANTOUQA on appended"],
        )],
    )?;
    fs::write(out.join("syn_append_stamped.pdf"), stamped)?;
    cases.push(json!({"file": "syn_append_stamped.pdf", "pages": 12, "texts": [{"page": 4, "text": "TANTOUQA on appended"}]}));

    fs::write(
        out.join("manifest.json"),
        serde_json::to_string_pretty(&cases)?,
    )?;
    println!(
        "synthetic: {} cases written to {}",
        cases.len(),
        out.display()
    );
    Ok(())
}

// ---------------------------------------------------------------- corpus

fn corpus(out: &Path, append_with: &Path, files: &[OsString]) -> Result<()> {
    let signature = signature_png(300, 120)?;
    let extra = fs::read(append_with)?;
    let extra_pages = page_count(&extra)?;
    let mut results = Vec::new();
    for (index, file) in files.iter().enumerate() {
        let path = PathBuf::from(file);
        let mut record =
            json!({"index": index, "path": path.to_string_lossy(), "append_pages": extra_pages});
        match run_corpus_file(out, index, &path, &extra, &signature, &mut record) {
            Ok(()) => record["engine"] = json!("ok"),
            Err(error) => record["engine"] = json!(format!("error: {error} / {error:?}")),
        }
        println!(
            "{index:3} {} {}",
            record["engine"],
            path.file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default()
        );
        results.push(record);
    }
    fs::write(
        out.join("corpus.json"),
        serde_json::to_string_pretty(&results)?,
    )?;
    Ok(())
}

fn run_corpus_file(
    out: &Path,
    index: usize,
    path: &Path,
    extra: &[u8],
    signature: &[u8],
    record: &mut Value,
) -> Result<()> {
    let input = fs::read(path)?;
    let started = Instant::now();
    let pages = page_count(&input)?;
    record["pages"] = json!(pages);
    record["page_count_ms"] = json!(started.elapsed().as_millis());

    let g = geometry(&input, 0)?;
    let (dw, dh) = g.display_size();
    record["rotation"] = json!(g.rotation);
    record["display_size"] = json!([dw, dh]);
    let text_at = (40.0, 60.0);
    let sig_at = (40.0, 80.0, 200.0, 80.0);
    let ops = vec![
        text_op(
            0,
            g.text_matrix(text_at.0, text_at.1),
            16.0,
            &["TANTOUQA STAMP ñ€"],
        ),
        image_op(
            0,
            g.image_matrix(sig_at.0, sig_at.1, sig_at.2, sig_at.3),
            signature,
        ),
    ];
    record["text_display_baseline"] = json!([text_at.0, text_at.1]);
    record["signature_display_rect"] =
        json!([sig_at.0, sig_at.1, sig_at.0 + sig_at.2, sig_at.1 + sig_at.3]);

    let started = Instant::now();
    let stamped = apply_edits(&input, &ops)?;
    record["stamp_ms"] = json!(started.elapsed().as_millis());
    let stamped_path = out.join(format!("c{index:03}_stamped.pdf"));
    fs::write(&stamped_path, &stamped)?;
    record["stamped"] = json!(stamped_path.to_string_lossy());
    record["input_bytes"] = json!(input.len());
    record["stamped_bytes"] = json!(stamped.len());

    let started = Instant::now();
    let appended = append(&stamped, &[AppendSource::Pdf(extra.to_vec())])?;
    record["append_ms"] = json!(started.elapsed().as_millis());
    let appended_path = out.join(format!("c{index:03}_appended.pdf"));
    fs::write(&appended_path, &appended)?;
    record["appended"] = json!(appended_path.to_string_lossy());

    // Page-tree edits on the real tree: rotate the first page, delete the last.
    let mut ops = vec![EditOp::Rotate {
        page_index: 0,
        degrees: 90,
    }];
    if pages > 1 {
        ops.push(EditOp::DeletePage {
            page_index: pages - 1,
        });
    }
    let edited = apply_edits(&input, &ops)?;
    let edited_path = out.join(format!("c{index:03}_edited.pdf"));
    fs::write(&edited_path, &edited)?;
    record["edited"] = json!(edited_path.to_string_lossy());
    Ok(())
}

// ---------------------------------------------------------------- encrypted

/// Edits and appends password-protected fixtures (`kuro123`, or none for
/// `owner_only`); the first argument is the PDF to append.
fn encrypted(out: &Path, args: &[OsString]) -> Result<()> {
    let (source, files) = args.split_first().ok_or("missing append source")?;
    let source = fs::read(source)?;
    fs::create_dir_all(out)?;
    for file in files {
        let path = Path::new(file);
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("bad name")?;
        let input = fs::read(path)?;
        let ops = [
            text_op(
                0,
                [1.0, 0.0, 0.0, 1.0, 72.0, 700.0],
                16.0,
                &["TANTOUQA SECRET STAMP"],
            ),
            image_op(
                0,
                [200.0, 0.0, 0.0, 80.0, 72.0, 560.0],
                &signature_png(300, 120)?,
            ),
            EditOp::Rotate {
                page_index: 1,
                degrees: 90,
            },
            EditOp::DeletePage { page_index: 2 },
        ];
        let password = (stem != "owner_only").then_some("kuro123");
        let edited = apply_edits_with_password(&input, &ops, password)?;
        fs::write(out.join(format!("{stem}_edited.pdf")), edited)?;
        let appended =
            append_with_password(&input, &[AppendSource::Pdf(source.clone())], password)?;
        fs::write(out.join(format!("{stem}_appended.pdf")), appended)?;
        let wrong = match apply_edits_with_password(&input, &ops, Some("wrong")) {
            Err(error) => error.code(),
            Ok(_) => "accepted",
        };
        println!("{stem}: wrong password -> {wrong}");
    }
    Ok(())
}

// ---------------------------------------------------------------- variants

/// Writes no-op, text-only and image-only outputs of one file (render-diff triage).
fn variants(out: &Path, path: &Path) -> Result<()> {
    let input = fs::read(path)?;
    let g = geometry(&input, 0)?;
    let text = text_op(0, g.text_matrix(40.0, 60.0), 16.0, &["TANTOUQA STAMP"]);
    let image = image_op(
        0,
        g.image_matrix(40.0, 80.0, 200.0, 80.0),
        &signature_png(300, 120)?,
    );
    fs::write(out.join("v_noop.pdf"), apply_edits(&input, &[])?)?;
    fs::write(out.join("v_text.pdf"), apply_edits(&input, &[text])?)?;
    fs::write(out.join("v_image.pdf"), apply_edits(&input, &[image])?)?;
    Ok(())
}

// ---------------------------------------------------------------- perf

fn perf(out: &Path, files: &[OsString]) -> Result<()> {
    // Build a large document by appending the given files until it has at
    // least 300 pages and 50 MB, then time page_count and one stamp.
    let mut sources = Vec::new();
    for file in files {
        sources.push(fs::read(file)?);
    }
    let mut big = sources.first().ok_or("no files")?.clone();
    let mut round = 0;
    while page_count(&big)? < 300 || big.len() < 50 * 1024 * 1024 {
        let next = sources[round % sources.len()].clone();
        big = append(&big, &[AppendSource::Pdf(next)])?;
        round += 1;
        if round > 200 {
            break;
        }
    }
    fs::write(out.join("perf_big.pdf"), &big)?;
    let started = Instant::now();
    let pages = page_count(&big)?;
    let count_ms = started.elapsed().as_millis();
    let g = geometry(&big, (pages / 2) as usize)?;
    let ops = [
        text_op(
            pages / 2,
            g.text_matrix(40.0, 60.0),
            16.0,
            &["TANTOUQA PERF"],
        ),
        image_op(
            pages / 2,
            g.image_matrix(40.0, 80.0, 200.0, 80.0),
            &signature_png(300, 120)?,
        ),
    ];
    let started = Instant::now();
    let stamped = apply_edits(&big, &ops)?;
    let stamp_ms = started.elapsed().as_millis();
    fs::write(out.join("perf_stamped.pdf"), &stamped)?;
    let report = json!({"pages": pages, "bytes": big.len(), "page_count_ms": count_ms, "stamp_and_save_ms": stamp_ms,
        "stamped_bytes": stamped.len(), "stamp_page": pages / 2});
    println!("{report}");
    fs::write(out.join("perf.json"), report.to_string())?;
    Ok(())
}
