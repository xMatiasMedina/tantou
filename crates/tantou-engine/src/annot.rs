//! Highlight annotations: adding them, and recolouring or removing ones already
//! in the document (whoever made them).
//!
//! A highlight is a standard `/Highlight` annotation, so other readers list it,
//! recolour it and delete it as their own. Its appearance fills each quad with
//! the colour under a Multiply blend, so the text stays dark under it.

use std::fmt::Write as _;

use lopdf::{dictionary, Document, Object, ObjectId, Stream};

use crate::content;
use crate::error::structure;
use crate::ops::HighlightStamp;
use crate::EngineError;

/// Name of the Multiply graphics state inside the appearance.
const BLEND_STATE: &str = "TantouMultiply";

/// Adds a highlight annotation to `page`.
pub(crate) fn add_highlight(
    doc: &mut Document,
    page: ObjectId,
    stamp: &HighlightStamp,
) -> Result<(), EngineError> {
    if stamp.quads.is_empty() {
        return Ok(());
    }
    let color = checked_color(stamp.color)?;
    let rect = bounds(&stamp.quads)?;
    let appearance = appearance(doc, &stamp.quads, color, rect)?;
    let quad_points: Vec<Object> = stamp
        .quads
        .iter()
        .flatten()
        .map(|v| Object::Real(*v))
        .collect();
    let annotation = dictionary! {
        "Type" => "Annot",
        "Subtype" => "Highlight",
        "Rect" => rect.iter().map(|v| Object::Real(*v)).collect::<Vec<_>>(),
        "QuadPoints" => quad_points,
        "C" => color.iter().map(|v| Object::Real(*v)).collect::<Vec<_>>(),
        // Printable, like the highlighted text.
        "F" => 4,
        "P" => Object::Reference(page),
        "AP" => dictionary! { "N" => Object::Reference(appearance) },
    };
    let id = doc.add_object(annotation);
    annots_mut(doc, page)?.push(Object::Reference(id));
    Ok(())
}

/// Gives the highlight `annotation` on `page` a new colour.
pub(crate) fn recolor(
    doc: &mut Document,
    page: ObjectId,
    annotation: ObjectId,
    color: [f64; 3],
) -> Result<(), EngineError> {
    let color = checked_color(color)?;
    check_on_page(doc, page, annotation)?;
    let quads = highlight_quads(doc, annotation)?;
    let rect = bounds(&quads)?;
    let appearance = appearance(doc, &quads, color, rect)?;
    let dict = doc.get_dictionary_mut(annotation).map_err(structure)?;
    dict.set(
        "C",
        color.iter().map(|v| Object::Real(*v)).collect::<Vec<_>>(),
    );
    dict.set("AP", dictionary! { "N" => Object::Reference(appearance) });
    Ok(())
}

/// Takes `annotation` off `page`.
pub(crate) fn remove(
    doc: &mut Document,
    page: ObjectId,
    annotation: ObjectId,
) -> Result<(), EngineError> {
    check_on_page(doc, page, annotation)?;
    annots_mut(doc, page)?.retain(|o| o.as_reference().ok() != Some(annotation));
    Ok(())
}

fn check_on_page(doc: &Document, page: ObjectId, annotation: ObjectId) -> Result<(), EngineError> {
    let page_dict = doc.get_dictionary(page).map_err(structure)?;
    let annots = match page_dict.get(b"Annots") {
        Ok(Object::Reference(id)) => doc.get_object(*id).and_then(Object::as_array).ok(),
        Ok(Object::Array(items)) => Some(items),
        _ => None,
    };
    let found = annots.is_some_and(|items| {
        items
            .iter()
            .any(|o| o.as_reference().ok() == Some(annotation))
    });
    if found {
        Ok(())
    } else {
        Err(EngineError::InvalidStamp(
            "that annotation isn't on this page".into(),
        ))
    }
}

/// The quads of a highlight annotation, in user space.
fn highlight_quads(doc: &Document, annotation: ObjectId) -> Result<Vec<[f64; 8]>, EngineError> {
    let dict = doc.get_dictionary(annotation).map_err(structure)?;
    if dict.get(b"Subtype").and_then(Object::as_name).ok() != Some(&b"Highlight"[..]) {
        return Err(EngineError::InvalidStamp("not a highlight".into()));
    }
    let numbers: Vec<f64> = dict
        .get(b"QuadPoints")
        .and_then(Object::as_array)
        .map_err(structure)?
        .iter()
        .filter_map(number)
        .collect();
    let (quads, _) = numbers.as_chunks::<8>();
    if quads.is_empty() {
        return Err(EngineError::InvalidStamp("highlight has no area".into()));
    }
    Ok(quads.to_vec())
}

fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Integer(v) => Some(*v as f64),
        Object::Real(v) => Some(*v),
        _ => None,
    }
}

/// The page's `/Annots` array, created when missing; follows an indirect array.
fn annots_mut(doc: &mut Document, page: ObjectId) -> Result<&mut Vec<Object>, EngineError> {
    let indirect = match doc.get_dictionary(page).map_err(structure)?.get(b"Annots") {
        Ok(Object::Reference(id)) => Some(*id),
        Ok(Object::Array(_)) => None,
        _ => {
            doc.get_dictionary_mut(page)
                .map_err(structure)?
                .set("Annots", Vec::<Object>::new());
            None
        }
    };
    match indirect {
        Some(id) => doc
            .get_object_mut(id)
            .and_then(Object::as_array_mut)
            .map_err(structure),
        None => doc
            .get_dictionary_mut(page)
            .map_err(structure)?
            .get_mut(b"Annots")
            .and_then(Object::as_array_mut)
            .map_err(structure),
    }
}

/// The appearance: every quad filled with `color`, multiplied over the page.
fn appearance(
    doc: &mut Document,
    quads: &[[f64; 8]],
    color: [f64; 3],
    rect: [f64; 4],
) -> Result<ObjectId, EngineError> {
    let [r, g, b] = color.map(content::num);
    let mut ops = format!("/{BLEND_STATE} gs\n{r} {g} {b} rg\n");
    for q in quads {
        // QuadPoints corners: upper-left, upper-right, lower-left, lower-right.
        let [x1, y1, x2, y2, x3, y3, x4, y4] = q.map(content::num);
        // Writing to a String cannot fail.
        let _ = writeln!(ops, "{x1} {y1} m {x2} {y2} l {x4} {y4} l {x3} {y3} l h");
    }
    ops.push_str("f\n");
    let dict = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Form",
        "BBox" => rect.iter().map(|v| Object::Real(*v)).collect::<Vec<_>>(),
        "Resources" => dictionary! {
            "ExtGState" => dictionary! {
                BLEND_STATE => dictionary! { "Type" => "ExtGState", "BM" => "Multiply" },
            },
        },
    };
    let mut stream = Stream::new(dict, ops.into_bytes());
    stream.compress().map_err(structure)?;
    Ok(doc.add_object(stream))
}

/// The smallest rectangle `[x0 y0 x1 y1]` around every quad.
fn bounds(quads: &[[f64; 8]]) -> Result<[f64; 4], EngineError> {
    let mut rect = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for q in quads {
        for point in q.as_chunks::<2>().0 {
            let [x, y] = *point;
            if !x.is_finite() || !y.is_finite() || x.abs() > 1.0e7 || y.abs() > 1.0e7 {
                return Err(EngineError::InvalidStamp(
                    "highlight point is out of range".into(),
                ));
            }
            rect = [
                rect[0].min(x),
                rect[1].min(y),
                rect[2].max(x),
                rect[3].max(y),
            ];
        }
    }
    Ok(rect)
}

fn checked_color(color: [f64; 3]) -> Result<[f64; 3], EngineError> {
    if color.iter().any(|c| !c.is_finite()) {
        return Err(EngineError::InvalidStamp("colour is not a number".into()));
    }
    Ok(color.map(|c| c.clamp(0.0, 1.0)))
}
