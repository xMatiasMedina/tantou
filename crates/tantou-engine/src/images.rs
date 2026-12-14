//! Images a page draws: where they are, and taking them out.
//!
//! Images are counted in drawing order: image XObjects painted with `Do`
//! and inline images (`BI` … `EI`) in the page's own content, and images
//! drawn inside the Form XObjects it paints. Taking one out removes that
//! paint operation; the image data itself goes when nothing else uses it.

use lopdf::{Document, Object, ObjectId};
use serde::Serialize;

use crate::pagecontent::{self, Matrix, Part, IDENTITY};
use crate::EngineError;

/// An image drawn on a page.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PageImage {
    /// 0-based page index.
    pub page_index: u32,
    /// 0-based position among the page's images, in drawing order.
    pub index: u32,
    /// Bounding box in the page's default user space: `[x0, y0, x1, y1]`.
    pub rect: [f64; 4],
    /// Size in pixels.
    pub pixel_width: i64,
    /// Size in pixels.
    pub pixel_height: i64,
}

/// Where a paint operation is: the stream and the operation's position.
struct Found {
    stream: ObjectId,
    op: usize,
    image: PageImage,
}

/// Forms nested deeper than this are not searched.
const MAX_FORM_DEPTH: usize = 8;

fn pixels(dict: &lopdf::Dictionary) -> (i64, i64) {
    let get = |long: &[u8], short: &[u8]| {
        dict.get(long)
            .or_else(|_| dict.get(short))
            .and_then(Object::as_i64)
            .unwrap_or(0)
    };
    (get(b"Width", b"W"), get(b"Height", b"H"))
}

struct Walker<'a> {
    doc: &'a Document,
    page_index: u32,
    found: Vec<Found>,
}

impl Walker<'_> {
    fn walk(
        &mut self,
        parts: &[Part],
        xobjects: Option<&lopdf::Dictionary>,
        start: Matrix,
        depth: usize,
    ) {
        let mut ctm = start;
        let mut saved = Vec::new();
        for part in parts {
            for (i, op) in part.ops.iter().enumerate() {
                match op.operator.as_str() {
                    "q" => saved.push(ctm),
                    "Q" => ctm = saved.pop().unwrap_or(start),
                    "cm" => {
                        if let Some(m) = pagecontent::matrix_of(&op.operands) {
                            ctm = pagecontent::multiply(&m, &ctm);
                        }
                    }
                    "BI" => {
                        if let Some(Object::Stream(image)) = op.operands.first() {
                            let (w, h) = pixels(&image.dict);
                            self.push(part.id, i, &ctm, w, h);
                        }
                    }
                    "Do" => {
                        let (Some(name), Some(xobjects)) =
                            (op.operands.first().and_then(|n| n.as_name().ok()), xobjects)
                        else {
                            continue;
                        };
                        let Some((id, subtype)) = pagecontent::xobject(self.doc, xobjects, name)
                        else {
                            continue;
                        };
                        let Ok(stream) = self.doc.get_object(id).and_then(Object::as_stream) else {
                            continue;
                        };
                        if subtype == b"Image" {
                            let (w, h) = pixels(&stream.dict);
                            self.push(part.id, i, &ctm, w, h);
                        } else if subtype == b"Form" && depth < MAX_FORM_DEPTH {
                            let matrix = stream
                                .dict
                                .get(b"Matrix")
                                .ok()
                                .and_then(|m| m.as_array().ok())
                                .and_then(|m| pagecontent::matrix_of(m))
                                .unwrap_or(IDENTITY);
                            let inner = pagecontent::form_xobjects(self.doc, id);
                            if let Some(form) = pagecontent::read_stream(self.doc, id) {
                                let at = pagecontent::multiply(&matrix, &ctm);
                                self.walk(&[form], inner.as_ref(), at, depth + 1);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn push(&mut self, stream: ObjectId, op: usize, ctm: &Matrix, w: i64, h: i64) {
        let index = u32::try_from(self.found.len()).unwrap_or(u32::MAX);
        self.found.push(Found {
            stream,
            op,
            image: PageImage {
                page_index: self.page_index,
                index,
                rect: pagecontent::unit_box(ctm),
                pixel_width: w,
                pixel_height: h,
            },
        });
    }
}

fn find(doc: &Document, page: ObjectId, page_index: u32) -> Vec<Found> {
    let parts = pagecontent::read_page(doc, page);
    let xobjects = pagecontent::page_xobjects(doc, page);
    let mut walker = Walker {
        doc,
        page_index,
        found: Vec::new(),
    };
    walker.walk(&parts, xobjects.as_ref(), IDENTITY, 0);
    walker.found
}

/// The images a page draws, in drawing order.
pub(crate) fn list(doc: &Document, page: ObjectId, page_index: u32) -> Vec<PageImage> {
    find(doc, page, page_index)
        .into_iter()
        .map(|f| f.image)
        .collect()
}

/// Takes image `index` off the page.
pub(crate) fn remove(
    doc: &mut Document,
    page: ObjectId,
    page_index: u32,
    index: u32,
) -> Result<(), EngineError> {
    let found = find(doc, page, page_index);
    let Some(target) = found.iter().find(|f| f.image.index == index) else {
        return Err(EngineError::NothingToChange(format!(
            "Page {} has no image {} (it has {}).",
            page_index.saturating_add(1),
            index.saturating_add(1),
            found.len()
        )));
    };
    let Some(mut part) = pagecontent::read_stream(doc, target.stream) else {
        return Err(EngineError::NothingToChange(
            "The image's content couldn't be read.".into(),
        ));
    };
    part.ops.remove(target.op);
    part.changed = true;
    pagecontent::write(doc, vec![part])?;
    Ok(())
}
