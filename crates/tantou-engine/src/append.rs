//! Adding pages: the pages of other PDFs, images as new pages, and blank
//! pages, at the start or the end of a document.

use std::collections::{HashMap, HashSet};

use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};

use crate::error::structure;
use crate::ops::{AppendSource, InsertAt};
use crate::{content, document, image, pagetree, EngineError};

/// A4 portrait in points.
const A4_WIDTH: f64 = 595.276;
const A4_HEIGHT: f64 = 841.89;
/// US Letter, the usual default when a page has no `/MediaBox` at all.
const DEFAULT_MEDIA_BOX: [i64; 4] = [0, 0, 612, 792];
/// Resource name of the image on an image page.
const IMAGE_NAME: &str = "TantouIm1";

/// Where the next added page goes: a node's `/Kids` grows at a moving index
/// (so several sources keep their order), or the root's `/Kids` at the end.
struct Slot {
    root: ObjectId,
    next: Option<usize>,
}

impl Slot {
    fn attach(&mut self, doc: &mut Document, page: ObjectId) -> Result<(), EngineError> {
        match &mut self.next {
            Some(index) => {
                pagetree::insert_kid(doc, self.root, *index, page)?;
                *index += 1;
                Ok(())
            }
            None => pagetree::push_kid(doc, self.root, page),
        }
    }
}

/// Adds every source, in order, at `at`. Added pages carry all their
/// inheritable attributes, so whichever node they land under changes nothing.
pub(crate) fn insert_all(
    doc: &mut Document,
    sources: &[AppendSource],
    at: InsertAt,
) -> Result<(), EngineError> {
    let root = pagetree::root_id(doc)?;
    // The page a blank page copies its shape from, fixed before anything is added.
    let pages = pagetree::walk(doc)?.pages;
    let after = match at {
        InsertAt::After(index) if index + 1 < pages.len() => pages.get(index),
        _ => None,
    };
    let neighbour = match at {
        InsertAt::Start => pages.first(),
        InsertAt::End => pages.last(),
        InsertAt::After(index) => pages.get(index).or_else(|| pages.last()),
    }
    .map(|entry| entry.id);
    // After a page: next to it, in the same node of the page tree.
    let mut slot = match (at, after.and_then(|entry| entry.path.last())) {
        (InsertAt::Start, _) => Slot {
            root,
            next: Some(0),
        },
        (InsertAt::After(_), Some(&(parent, index))) => Slot {
            root: parent,
            next: Some(index + 1),
        },
        _ => Slot { root, next: None },
    };
    for (index, source) in sources.iter().enumerate() {
        let result = match source {
            AppendSource::Pdf(bytes) => append_pdf(doc, &mut slot, bytes),
            AppendSource::Image(bytes) => append_image(doc, &mut slot, bytes),
            AppendSource::BlankPage => append_blank(doc, &mut slot, neighbour),
        };
        result.map_err(|error| EngineError::AppendSource {
            index,
            error: Box::new(error),
        })?;
    }
    pagetree::recount(doc, root);
    Ok(())
}

/// Moves all pages of another PDF into `doc`.
///
/// Only objects reachable from the source pages are copied (never the
/// source catalog or its page-tree nodes); they are renumbered above
/// `doc.max_id`, and references to anything not copied become `null`.
fn append_pdf(doc: &mut Document, slot: &mut Slot, bytes: &[u8]) -> Result<(), EngineError> {
    let root = slot.root;
    let mut source = document::load(bytes)?;
    let tree = pagetree::walk(&source)?;
    if tree.pages.is_empty() {
        return Err(EngineError::invalid("the PDF has no pages"));
    }

    let mut unique_pages = Vec::new();
    let mut page_set = HashSet::new();
    for entry in &tree.pages {
        if page_set.insert(entry.id) {
            unique_pages.push(entry.id);
        }
    }
    for &page in &unique_pages {
        materialise_inherited(&mut source, page)?;
    }

    let mut excluded = tree.nodes.clone();
    if let Ok(catalog) = source.trailer.get(b"Root").and_then(Object::as_reference) {
        excluded.insert(catalog);
    }
    let reachable = reachable_objects(&source, &unique_pages, &page_set, &excluded);

    let mut next_id = doc.max_id;
    let mut renumber = HashMap::with_capacity(reachable.len());
    for id in &reachable {
        next_id = next_id
            .checked_add(1)
            .ok_or_else(|| EngineError::invalid("too many objects"))?;
        renumber.insert(*id, (next_id, 0));
    }
    let annotations = page_annotations(&source, &unique_pages);
    for id in &reachable {
        let (Some(mut object), Some(&new_id)) = (source.objects.remove(id), renumber.get(id))
        else {
            continue;
        };
        remap_references(&mut object, &renumber);
        if let Object::Dictionary(dict) = &mut object {
            if page_set.contains(id) {
                dict.set("Parent", Object::Reference(root));
                // The source structure tree is not carried over; these keys
                // would index into the base document's /ParentTree instead.
                dict.remove(b"StructParents");
            } else if annotations.contains(id) {
                dict.remove(b"StructParent");
            }
        }
        doc.objects.insert(new_id, object);
    }
    doc.max_id = next_id;

    // A page listed twice in the source tree gets a copy, so that every
    // page object has exactly one parent.
    let mut used = HashSet::new();
    for entry in &tree.pages {
        let new_id = *renumber
            .get(&entry.id)
            .ok_or_else(|| EngineError::invalid("page object vanished"))?;
        let kid = if used.insert(new_id) {
            new_id
        } else {
            let copy = doc.get_object(new_id).map_err(structure)?.clone();
            doc.try_add_object(copy).map_err(structure)?
        };
        slot.attach(doc, kid)?;
    }

    if version_rank(&source.version) > version_rank(&doc.version) {
        doc.version = source.version.clone();
    }
    Ok(())
}

/// Ids of the annotation dictionaries listed in the pages' `/Annots`.
fn page_annotations(source: &Document, pages: &[ObjectId]) -> HashSet<ObjectId> {
    let mut ids = HashSet::new();
    for &page in pages {
        let annots = source
            .get_dictionary(page)
            .ok()
            .and_then(|dict| dict.get(b"Annots").ok())
            .and_then(|annots| pagetree::resolve(source, annots))
            .and_then(|annots| annots.as_array().ok());
        if let Some(annots) = annots {
            ids.extend(annots.iter().filter_map(|a| a.as_reference().ok()));
        }
    }
    ids
}

fn version_rank(version: &str) -> f64 {
    version.trim().parse().unwrap_or(1.0)
}

/// Writes the inheritable attributes onto the page itself, so it looks the
/// same under its new parent (whose own inheritable values must not leak in).
fn materialise_inherited(source: &mut Document, page: ObjectId) -> Result<(), EngineError> {
    let resources = pagetree::inherited(source, page, b"Resources")
        .unwrap_or_else(|| Object::Dictionary(Dictionary::new()));
    let media_box = pagetree::inherited(source, page, b"MediaBox")
        .unwrap_or_else(|| Object::Array(DEFAULT_MEDIA_BOX.map(Object::Integer).to_vec()));
    let crop_box =
        pagetree::inherited(source, page, b"CropBox").unwrap_or_else(|| media_box.clone());
    let rotate = pagetree::inherited(source, page, b"Rotate").unwrap_or(Object::Integer(0));

    let dict = source.get_dictionary_mut(page).map_err(structure)?;
    dict.set("Resources", resources);
    dict.set("MediaBox", media_box);
    dict.set("CropBox", crop_box);
    dict.set("Rotate", rotate);
    Ok(())
}

/// Ids of all objects reachable from `pages`, not entering `excluded` and
/// not following the pages' own `/Parent`. Sorted for a stable output.
fn reachable_objects(
    source: &Document,
    pages: &[ObjectId],
    page_set: &HashSet<ObjectId>,
    excluded: &HashSet<ObjectId>,
) -> Vec<ObjectId> {
    let mut seen: HashSet<ObjectId> = pages.iter().copied().collect();
    let mut pending: Vec<ObjectId> = pages.to_vec();
    while let Some(id) = pending.pop() {
        let Some(object) = source.objects.get(&id) else {
            continue;
        };
        let mut visit = |reference: ObjectId| {
            if !excluded.contains(&reference)
                && source.objects.contains_key(&reference)
                && seen.insert(reference)
            {
                pending.push(reference);
            }
        };
        visit_references(object, page_set.contains(&id), &mut visit);
    }
    let mut ids: Vec<ObjectId> = seen
        .into_iter()
        .filter(|id| source.objects.contains_key(id))
        .collect();
    ids.sort_unstable();
    ids
}

fn visit_references(object: &Object, skip_parent: bool, visit: &mut impl FnMut(ObjectId)) {
    match object {
        Object::Reference(id) => visit(*id),
        Object::Array(items) => items
            .iter()
            .for_each(|item| visit_references(item, false, visit)),
        Object::Dictionary(dict) => visit_dict(dict, skip_parent, visit),
        Object::Stream(stream) => visit_dict(&stream.dict, false, visit),
        _ => {}
    }
}

fn visit_dict(dict: &Dictionary, skip_parent: bool, visit: &mut impl FnMut(ObjectId)) {
    for (key, value) in dict.iter() {
        if skip_parent && key.as_slice() == b"Parent" {
            continue;
        }
        visit_references(value, false, visit);
    }
}

/// Points references at the renumbered objects; anything not copied becomes `null`.
fn remap_references(object: &mut Object, renumber: &HashMap<ObjectId, ObjectId>) {
    match object {
        Object::Reference(id) => {
            *object = renumber
                .get(id)
                .map_or(Object::Null, |new_id| Object::Reference(*new_id));
        }
        Object::Array(items) => items
            .iter_mut()
            .for_each(|item| remap_references(item, renumber)),
        Object::Dictionary(dict) => dict
            .iter_mut()
            .for_each(|(_, value)| remap_references(value, renumber)),
        Object::Stream(stream) => stream
            .dict
            .iter_mut()
            .for_each(|(_, value)| remap_references(value, renumber)),
        _ => {}
    }
}

/// Adds one A4 page (landscape when the image is wider than tall) with the
/// image scaled to fit, aspect ratio kept, centred, and turned upright
/// according to its EXIF orientation.
fn append_image(doc: &mut Document, slot: &mut Slot, bytes: &[u8]) -> Result<(), EngineError> {
    let image = image::add_image(doc, bytes)?;
    let (width, height) = image.display_size();
    let (page_width, page_height) = if width > height {
        (A4_HEIGHT, A4_WIDTH)
    } else {
        (A4_WIDTH, A4_HEIGHT)
    };
    let scale = (page_width / width).min(page_height / height);
    let (drawn_width, drawn_height) = (width * scale, height * scale);
    let x = (page_width - drawn_width) / 2.0;
    let y = (page_height - drawn_height) / 2.0;
    let placement = image.placement(x, y, drawn_width, drawn_height);

    let operators = format!(
        "q\n{} cm\n/{IMAGE_NAME} Do\nQ\n",
        content::matrix(&placement)
    );
    let mut contents = Stream::new(Dictionary::new(), operators.into_bytes());
    contents.compress().map_err(structure)?;
    let contents = doc.try_add_object(contents).map_err(structure)?;

    let page_box = || {
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Real(page_width),
            Object::Real(page_height),
        ])
    };
    let mut page = dictionary! {
        "Type" => "Page",
        "MediaBox" => page_box(),
        "CropBox" => page_box(),
        "Rotate" => 0,
        "Resources" => dictionary! {
            "XObject" => dictionary! { IMAGE_NAME => Object::Reference(image.id) },
        },
        "Contents" => Object::Reference(contents),
    };
    if image.has_soft_mask {
        page.set("Group", image::transparency_group());
        document::require_version(doc, "1.4");
    }
    let page = doc.try_add_object(page).map_err(structure)?;
    slot.attach(doc, page)
}

/// Adds one empty page with the neighbour's media box, crop box and rotation
/// (A4 portrait when there is no neighbour to copy).
fn append_blank(
    doc: &mut Document,
    slot: &mut Slot,
    neighbour: Option<ObjectId>,
) -> Result<(), EngineError> {
    let direct = |key: &[u8]| {
        let page = neighbour?;
        let value = pagetree::inherited(doc, page, key)?;
        pagetree::resolve(doc, &value).cloned()
    };
    let a4 = || {
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Real(A4_WIDTH),
            Object::Real(A4_HEIGHT),
        ])
    };
    let media_box = direct(b"MediaBox").filter(is_box).unwrap_or_else(a4);
    let crop_box = direct(b"CropBox").filter(is_box);
    let rotate = neighbour.map_or(0, |page| pagetree::effective_rotation(doc, page));

    let contents = doc
        .try_add_object(Stream::new(Dictionary::new(), Vec::new()))
        .map_err(structure)?;
    let mut page = dictionary! {
        "Type" => "Page",
        "MediaBox" => media_box,
        "Rotate" => rotate,
        "Resources" => Dictionary::new(),
        "Contents" => Object::Reference(contents),
    };
    if let Some(crop_box) = crop_box {
        page.set("CropBox", crop_box);
    }
    let page = doc.try_add_object(page).map_err(structure)?;
    slot.attach(doc, page)
}

/// A rectangle as PDF writes it: four numbers.
fn is_box(object: &Object) -> bool {
    object.as_array().is_ok_and(|items| {
        items.len() == 4
            && items
                .iter()
                .all(|n| matches!(n, Object::Integer(_) | Object::Real(_)))
    })
}
