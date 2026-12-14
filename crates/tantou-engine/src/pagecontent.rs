//! Reading and rewriting a page's content streams as operations, and the
//! Form XObjects they draw.

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, ObjectId};

use crate::error::structure;
use crate::pagetree;
use crate::EngineError;

/// Decoded content streams larger than this are left alone.
pub(crate) const MAX_CONTENT: usize = 64 * 1024 * 1024;

/// One content stream: its object, its operations, and whether they changed.
pub(crate) struct Part {
    pub(crate) id: ObjectId,
    pub(crate) ops: Vec<Operation>,
    pub(crate) changed: bool,
}

/// The streams of a page that can be decoded, in drawing order.
pub(crate) fn read_page(doc: &Document, page: ObjectId) -> Vec<Part> {
    doc.get_page_contents(page)
        .into_iter()
        .filter_map(|id| read_stream(doc, id))
        .collect()
}

/// One stream (page content or Form XObject) as operations.
pub(crate) fn read_stream(doc: &Document, id: ObjectId) -> Option<Part> {
    let stream = doc.get_object(id).and_then(Object::as_stream).ok()?;
    let data = stream.get_plain_content_with_limit(MAX_CONTENT).ok()?;
    let content = Content::decode_strict(&data).ok()?;
    Some(Part {
        id,
        ops: content.operations,
        changed: false,
    })
}

/// Writes back the parts that changed; returns how many did.
pub(crate) fn write(doc: &mut Document, parts: Vec<Part>) -> Result<usize, EngineError> {
    let mut written = 0;
    for part in parts.into_iter().filter(|p| p.changed) {
        let bytes = Content {
            operations: part.ops,
        }
        .encode()
        .map_err(structure)?;
        let stream = doc
            .get_object_mut(part.id)
            .and_then(Object::as_stream_mut)
            .map_err(structure)?;
        stream.set_plain_content(bytes);
        stream.compress().map_err(structure)?;
        written += 1;
    }
    Ok(written)
}

/// The page's effective `/Resources` `/XObject` dictionary.
pub(crate) fn page_xobjects(doc: &Document, page: ObjectId) -> Option<Dictionary> {
    let resources = pagetree::inherited(doc, page, b"Resources")?;
    let resources = pagetree::resolve_dict(doc, &resources)?;
    resources
        .get(b"XObject")
        .ok()
        .and_then(|x| pagetree::resolve_dict(doc, x))
        .cloned()
}

/// The `/XObject` dictionary of a Form XObject's own resources.
pub(crate) fn form_xobjects(doc: &Document, form: ObjectId) -> Option<Dictionary> {
    let stream = doc.get_object(form).and_then(Object::as_stream).ok()?;
    let resources = stream
        .dict
        .get(b"Resources")
        .ok()
        .and_then(|r| pagetree::resolve_dict(doc, r))?;
    resources
        .get(b"XObject")
        .ok()
        .and_then(|x| pagetree::resolve_dict(doc, x))
        .cloned()
}

/// What an XObject name in `xobjects` is: its id and `/Subtype`.
pub(crate) fn xobject(
    doc: &Document,
    xobjects: &Dictionary,
    name: &[u8],
) -> Option<(ObjectId, Vec<u8>)> {
    let id = xobjects.get(name).ok()?.as_reference().ok()?;
    let stream = doc.get_object(id).and_then(Object::as_stream).ok()?;
    let subtype = stream.dict.get(b"Subtype").and_then(Object::as_name).ok()?;
    Some((id, subtype.to_vec()))
}

pub(crate) type Matrix = [f64; 6];
pub(crate) const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `a` then `b` (row vectors: a point goes through `a` first).
pub(crate) fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

pub(crate) fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Integer(i) => Some(*i as f64),
        Object::Real(r) => Some(*r),
        _ => None,
    }
}

pub(crate) fn numbers(operands: &[Object]) -> Vec<f64> {
    operands.iter().filter_map(number).collect()
}

pub(crate) fn matrix_of(operands: &[Object]) -> Option<Matrix> {
    let n = numbers(operands);
    (n.len() == 6).then(|| [n[0], n[1], n[2], n[3], n[4], n[5]])
}

/// The bounding box of the unit square drawn through `m`.
pub(crate) fn unit_box(m: &Matrix) -> [f64; 4] {
    let corners = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
        .map(|(x, y)| (x * m[0] + y * m[2] + m[4], x * m[1] + y * m[3] + m[5]));
    let xs = corners.map(|c| c.0);
    let ys = corners.map(|c| c.1);
    [
        xs.iter().copied().fold(f64::INFINITY, f64::min),
        ys.iter().copied().fold(f64::INFINITY, f64::min),
        xs.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        ys.iter().copied().fold(f64::NEG_INFINITY, f64::max),
    ]
}
