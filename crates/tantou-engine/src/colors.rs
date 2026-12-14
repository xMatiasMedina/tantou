//! The colours a page paints with: listing them, swapping one for another,
//! and painting a background behind the page.
//!
//! Colours are read from the fill and stroke operators (`g`, `rg`, `k`,
//! `sc`, `scn` and their stroke forms) with 1, 3 or 4 numbers, as grey, RGB
//! or CMYK, in the page's content and the Form XObjects it draws. Text drawn
//! before any colour is set is black.

use std::collections::BTreeSet;

use lopdf::content::Operation;
use lopdf::{Document, Object, ObjectId, Stream};
use serde::{Deserialize, Serialize};

use crate::error::structure;
use crate::pagecontent::{self, Part};
use crate::{pagetree, EngineError};

/// A colour and how much a page uses it.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ColorUse {
    /// `#rrggbb`.
    pub color: String,
    /// Text-showing operations drawn in it.
    pub text: u32,
    /// Times it is set as the fill colour (text, shapes).
    pub fill: u32,
    /// Times it is set as the stroke colour (lines, outlines).
    pub stroke: u32,
}

/// Which paint a colour swap changes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ColorTarget {
    /// Fill and stroke.
    #[default]
    All,
    /// Fill only: text and filled shapes.
    Fill,
    /// Stroke only: lines and outlines.
    Stroke,
}

const FILL: [&str; 5] = ["g", "rg", "k", "sc", "scn"];
const STROKE: [&str; 5] = ["G", "RG", "K", "SC", "SCN"];
const SHOW: [&str; 4] = ["Tj", "TJ", "'", "\""];
const MAX_FORM_DEPTH: usize = 8;

fn rgb(n: &[f64]) -> Option<[f64; 3]> {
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

/// `#rrggbb` for a colour.
pub(crate) fn hex(c: [f64; 3]) -> String {
    let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(c[0]), byte(c[1]), byte(c[2]))
}

fn close(a: [f64; 3], b: [f64; 3], tolerance: f64) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tolerance)
}

/// The page's content streams and every Form XObject it draws, once each.
fn streams(doc: &Document, page: ObjectId) -> Vec<Part> {
    let mut parts = pagecontent::read_page(doc, page);
    let mut seen: BTreeSet<ObjectId> = parts.iter().map(|p| p.id).collect();
    let mut queue: Vec<(Option<lopdf::Dictionary>, Vec<usize>, usize)> = vec![(
        pagecontent::page_xobjects(doc, page),
        (0..parts.len()).collect(),
        0,
    )];
    while let Some((xobjects, indexes, depth)) = queue.pop() {
        let Some(xobjects) = xobjects else { continue };
        let mut names = Vec::new();
        for i in indexes {
            for op in parts[i].ops.iter().filter(|op| op.operator == "Do") {
                if let Some(name) = op.operands.first().and_then(|n| n.as_name().ok()) {
                    names.push(name.to_vec());
                }
            }
        }
        for name in names {
            let Some((id, subtype)) = pagecontent::xobject(doc, &xobjects, &name) else {
                continue;
            };
            if subtype != b"Form" || depth >= MAX_FORM_DEPTH || !seen.insert(id) {
                continue;
            }
            if let Some(form) = pagecontent::read_stream(doc, id) {
                parts.push(form);
                queue.push((
                    pagecontent::form_xobjects(doc, id),
                    vec![parts.len() - 1],
                    depth + 1,
                ));
            }
        }
    }
    parts
}

/// The position of `c` in `uses`, added when new.
fn entry(uses: &mut Vec<ColorUse>, c: [f64; 3]) -> usize {
    let key = hex(c);
    if let Some(i) = uses.iter().position(|u| u.color == key) {
        return i;
    }
    uses.push(ColorUse {
        color: key,
        text: 0,
        fill: 0,
        stroke: 0,
    });
    uses.len() - 1
}

/// Adds the page's colours to `uses`.
pub(crate) fn list(doc: &Document, page: ObjectId, uses: &mut Vec<ColorUse>) {
    for part in streams(doc, page) {
        let mut fill = [0.0; 3];
        let mut saved = Vec::new();
        for op in &part.ops {
            let name = op.operator.as_str();
            if name == "q" {
                saved.push(fill);
            } else if name == "Q" {
                fill = saved.pop().unwrap_or([0.0; 3]);
            } else if let Some(c) = rgb(&pagecontent::numbers(&op.operands)) {
                if FILL.contains(&name) {
                    fill = c;
                    let i = entry(uses, c);
                    uses[i].fill += 1;
                } else if STROKE.contains(&name) {
                    let i = entry(uses, c);
                    uses[i].stroke += 1;
                }
            }
            if SHOW.contains(&name) {
                let i = entry(uses, fill);
                uses[i].text += 1;
            }
        }
    }
}

/// Swaps colours close to `from` for `to`; returns how many were changed.
pub(crate) fn swap(
    doc: &mut Document,
    page: ObjectId,
    from: [f64; 3],
    to: [f64; 3],
    tolerance: f64,
    target: ColorTarget,
    changed_forms: &mut BTreeSet<ObjectId>,
) -> Result<usize, EngineError> {
    let mut parts = streams(doc, page);
    // A form shared by several pages is changed once.
    parts.retain(|p| !changed_forms.contains(&p.id));
    let to_numbers = || {
        to.iter()
            .map(|v| Object::Real(v.clamp(0.0, 1.0)))
            .collect::<Vec<_>>()
    };
    let mut count = 0;
    let page_streams: BTreeSet<ObjectId> = doc.get_page_contents(page).into_iter().collect();
    for part in &mut parts {
        for op in &mut part.ops {
            let fill = FILL.contains(&op.operator.as_str());
            let stroke = STROKE.contains(&op.operator.as_str());
            let wanted = match target {
                ColorTarget::All => fill || stroke,
                ColorTarget::Fill => fill,
                ColorTarget::Stroke => stroke,
            };
            if !wanted {
                continue;
            }
            let Some(c) = rgb(&pagecontent::numbers(&op.operands)) else {
                continue;
            };
            // Patterns (scn with a name) have numbers too; leave them.
            if op.operands.iter().any(|o| o.as_name().is_ok()) || !close(c, from, tolerance) {
                continue;
            }
            *op = Operation::new(if fill { "rg" } else { "RG" }, to_numbers());
            part.changed = true;
            count += 1;
        }
    }
    // Black is also the colour of anything drawn before a colour is set.
    if close(from, [0.0; 3], tolerance) {
        if let Some(first) = parts.iter_mut().find(|p| page_streams.contains(&p.id)) {
            let mut start = Vec::new();
            if target != ColorTarget::Stroke {
                start.push(Operation::new("rg", to_numbers()));
            }
            if target != ColorTarget::Fill {
                start.push(Operation::new("RG", to_numbers()));
            }
            first.ops.splice(0..0, start);
            first.changed = true;
            count += 1;
        }
    }
    for part in &parts {
        if part.changed && !page_streams.contains(&part.id) {
            changed_forms.insert(part.id);
        }
    }
    pagecontent::write(doc, parts)?;
    Ok(count)
}

/// Paints `color` over the whole page, under its content.
pub(crate) fn background(
    doc: &mut Document,
    page: ObjectId,
    color: [f64; 3],
) -> Result<(), EngineError> {
    let media = pagetree::inherited(doc, page, b"CropBox")
        .or_else(|| pagetree::inherited(doc, page, b"MediaBox"))
        .and_then(|b| {
            pagetree::resolve(doc, &b)
                .and_then(|b| b.as_array().ok())
                .map(|b| pagecontent::numbers(b))
        })
        .filter(|b| b.len() == 4)
        .unwrap_or_else(|| vec![0.0, 0.0, 612.0, 792.0]);
    let [r, g, b] = color.map(|c| crate::content::num(c.clamp(0.0, 1.0)));
    let [x0, y0, x1, y1] = [media[0], media[1], media[2], media[3]];
    let ops = format!(
        "q {r} {g} {b} rg {} {} {} {} re f Q\n",
        crate::content::num(x0.min(x1)),
        crate::content::num(y0.min(y1)),
        crate::content::num((x1 - x0).abs()),
        crate::content::num((y1 - y0).abs()),
    );
    let id = doc.add_object(Stream::new(lopdf::Dictionary::new(), ops.into_bytes()));
    let mut contents: Vec<Object> = doc
        .get_page_contents(page)
        .into_iter()
        .map(Object::Reference)
        .collect();
    contents.insert(0, Object::Reference(id));
    doc.get_dictionary_mut(page)
        .map_err(structure)?
        .set("Contents", Object::Array(contents));
    Ok(())
}
