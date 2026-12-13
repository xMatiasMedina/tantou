//! Page-tree walking and editing that tolerates real-world damage: missing
//! `/Type` entries, indirect `/Kids` arrays, cycles and wrong `/Count` values.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId};

use crate::EngineError;

/// Deepest page tree we follow; real trees are a handful of levels deep.
const MAX_TREE_DEPTH: usize = 64;
/// Longest `/Parent` chain followed when looking up inherited attributes.
const MAX_PARENT_CHAIN: usize = 64;

/// One page in document order.
#[derive(Debug, Clone)]
pub(crate) struct PageEntry {
    /// The page dictionary's object id.
    pub id: ObjectId,
    /// `(node, index into that node's /Kids)` from the root down to the page.
    pub path: Vec<(ObjectId, usize)>,
}

/// The pages of a document, in order, plus the intermediate nodes met.
#[derive(Debug, Clone)]
pub(crate) struct PageTree {
    /// The root `/Pages` node.
    pub root: ObjectId,
    /// Leaf pages in document order.
    pub pages: Vec<PageEntry>,
    /// Every `/Pages` node reached (the root included).
    pub nodes: HashSet<ObjectId>,
}

/// What a `/Kids` entry points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Node,
    Page,
}

/// The root `/Pages` node of the document.
pub(crate) fn root_id(doc: &Document) -> Result<ObjectId, EngineError> {
    let catalog = doc
        .catalog()
        .map_err(|e| EngineError::invalid(format!("no document catalog: {e}")))?;
    catalog
        .get(b"Pages")
        .and_then(Object::as_reference)
        .map_err(|e| EngineError::invalid(format!("no page tree: {e}")))
}

/// Lists the pages in document order.
pub(crate) fn walk(doc: &Document) -> Result<PageTree, EngineError> {
    let root = root_id(doc)?;
    let mut tree = PageTree {
        root,
        pages: Vec::new(),
        nodes: HashSet::from([root]),
    };
    let mut path = Vec::new();
    walk_node(doc, root, 0, &mut path, &mut tree);
    Ok(tree)
}

fn walk_node(
    doc: &Document,
    node: ObjectId,
    depth: usize,
    path: &mut Vec<(ObjectId, usize)>,
    tree: &mut PageTree,
) {
    if depth > MAX_TREE_DEPTH {
        return;
    }
    let Some(kids) = kids(doc, node) else {
        return;
    };
    for (index, kid) in kids.iter().enumerate() {
        let Ok(kid_id) = kid.as_reference() else {
            continue;
        };
        let Some(kind) = classify(doc, kid_id) else {
            continue;
        };
        path.push((node, index));
        match kind {
            Kind::Page => tree.pages.push(PageEntry {
                id: kid_id,
                path: path.clone(),
            }),
            Kind::Node => {
                if tree.nodes.insert(kid_id) {
                    walk_node(doc, kid_id, depth + 1, path, tree);
                }
            }
        }
        path.pop();
    }
}

/// A node is anything typed `/Pages`, or untyped with a `/Kids` array; any
/// other dictionary is a page.
fn classify(doc: &Document, id: ObjectId) -> Option<Kind> {
    let dict = doc.get_dictionary(id).ok()?;
    let kind = match dict.get(b"Type").and_then(Object::as_name) {
        Ok(b"Pages") => Kind::Node,
        Ok(b"Page") => Kind::Page,
        _ if kids(doc, id).is_some() => Kind::Node,
        _ => Kind::Page,
    };
    Some(kind)
}

/// The `/Kids` array of a node, following an indirect array.
fn kids(doc: &Document, node: ObjectId) -> Option<&Vec<Object>> {
    let dict = doc.get_dictionary(node).ok()?;
    match dict.get(b"Kids").ok()? {
        Object::Array(kids) => Some(kids),
        Object::Reference(id) => doc.get_object(*id).ok()?.as_array().ok(),
        _ => None,
    }
}

/// Mutable access to the `/Kids` array of a node (creating an empty one if
/// it is missing), following an indirect array.
fn kids_mut(doc: &mut Document, node: ObjectId) -> Result<&mut Vec<Object>, EngineError> {
    let indirect = doc
        .get_dictionary(node)
        .map_err(crate::error::structure)?
        .get(b"Kids")
        .and_then(Object::as_reference)
        .ok()
        .filter(|id| matches!(doc.get_object(*id), Ok(Object::Array(_))));
    match indirect {
        Some(id) => doc
            .get_object_mut(id)
            .and_then(Object::as_array_mut)
            .map_err(crate::error::structure),
        None => {
            let dict = doc
                .get_dictionary_mut(node)
                .map_err(crate::error::structure)?;
            if !matches!(dict.get(b"Kids"), Ok(Object::Array(_))) {
                dict.set("Kids", Object::Array(Vec::new()));
            }
            dict.get_mut(b"Kids")
                .and_then(Object::as_array_mut)
                .map_err(crate::error::structure)
        }
    }
}

/// Removes one page from the tree; intermediate nodes left empty are
/// removed too. Call [`recount`] afterwards.
pub(crate) fn remove_page(doc: &mut Document, entry: &PageEntry) -> Result<(), EngineError> {
    for level in (0..entry.path.len()).rev() {
        let (node, index) = entry.path[level];
        let kids = kids_mut(doc, node)?;
        if index >= kids.len() {
            return Err(EngineError::invalid("page tree changed unexpectedly"));
        }
        kids.remove(index);
        if !kids.is_empty() || level == 0 {
            break;
        }
    }
    Ok(())
}

/// Appends `page` as the last kid of `node` and points its `/Parent` there.
/// Call [`recount`] afterwards.
pub(crate) fn push_kid(
    doc: &mut Document,
    node: ObjectId,
    page: ObjectId,
) -> Result<(), EngineError> {
    kids_mut(doc, node)?.push(Object::Reference(page));
    doc.get_dictionary_mut(page)
        .map_err(crate::error::structure)?
        .set("Parent", Object::Reference(node));
    Ok(())
}

/// Inserts `page` into `node`'s `/Kids` at `index` (clamped to the end) and
/// points the page's `/Parent` at the node.
pub(crate) fn insert_kid(
    doc: &mut Document,
    node: ObjectId,
    index: usize,
    page: ObjectId,
) -> Result<(), EngineError> {
    let kids = kids_mut(doc, node)?;
    kids.insert(index.min(kids.len()), Object::Reference(page));
    doc.get_dictionary_mut(page)
        .map_err(crate::error::structure)?
        .set("Parent", Object::Reference(node));
    Ok(())
}

/// Rewrites `/Count` on every node so it matches what [`walk`] sees.
pub(crate) fn recount(doc: &mut Document, root: ObjectId) {
    let mut visited = HashSet::new();
    count_node(doc, root, 0, &mut visited);
}

fn count_node(
    doc: &mut Document,
    node: ObjectId,
    depth: usize,
    visited: &mut HashSet<ObjectId>,
) -> i64 {
    if depth > MAX_TREE_DEPTH || !visited.insert(node) {
        return 0;
    }
    let kid_ids: Vec<ObjectId> = kids(doc, node)
        .map(|kids| {
            kids.iter()
                .filter_map(|kid| kid.as_reference().ok())
                .collect()
        })
        .unwrap_or_default();
    let mut total = 0;
    for kid in kid_ids {
        match classify(doc, kid) {
            Some(Kind::Page) => total += 1,
            Some(Kind::Node) => total += count_node(doc, kid, depth + 1, visited),
            None => {}
        }
    }
    if let Ok(dict) = doc.get_dictionary_mut(node) {
        dict.set("Count", total);
    }
    total
}

/// An inheritable page attribute (`/Resources`, `/MediaBox`, `/CropBox`,
/// `/Rotate`): the page's own value, else the nearest ancestor's. The value
/// is returned as stored (it may be a reference).
pub(crate) fn inherited(doc: &Document, page: ObjectId, key: &[u8]) -> Option<Object> {
    let mut dict = doc.get_dictionary(page).ok()?;
    for _ in 0..MAX_PARENT_CHAIN {
        if let Ok(value) = dict.get(key) {
            if !matches!(value, Object::Null) {
                return Some(value.clone());
            }
        }
        let parent = dict.get(b"Parent").and_then(Object::as_reference).ok()?;
        dict = doc.get_dictionary(parent).ok()?;
    }
    None
}

/// Follows references to the final object.
pub(crate) fn resolve<'a>(doc: &'a Document, object: &'a Object) -> Option<&'a Object> {
    doc.dereference(object).ok().map(|(_, object)| object)
}

/// Follows references and returns the dictionary, if that is what it is.
pub(crate) fn resolve_dict<'a>(doc: &'a Document, object: &'a Object) -> Option<&'a Dictionary> {
    resolve(doc, object)?.as_dict().ok()
}

/// The page's effective `/Rotate`, normalised to 0, 90, 180 or 270.
pub(crate) fn effective_rotation(doc: &Document, page: ObjectId) -> i64 {
    let Some(value) = inherited(doc, page, b"Rotate") else {
        return 0;
    };
    let degrees = match resolve(doc, &value) {
        Some(Object::Integer(v)) => *v as f64,
        Some(Object::Real(v)) => *v,
        _ => 0.0,
    };
    normalise_rotation(degrees)
}

/// Rounds to the nearest multiple of 90 and wraps into 0..360.
pub(crate) fn normalise_rotation(degrees: f64) -> i64 {
    if !degrees.is_finite() {
        return 0;
    }
    let quarter_turns = (degrees / 90.0).round().rem_euclid(4.0);
    // `quarter_turns` is 0, 1, 2 or 3 here.
    (quarter_turns as i64) * 90
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;

    /// root -> [node A -> [p1, p2], p3 (untyped page), node B (untyped, indirect kids) -> [p4]]
    fn nested() -> (Document, Vec<ObjectId>) {
        let mut doc = Document::with_version("1.7");
        let root = doc.new_object_id();
        let node_a = doc.new_object_id();
        let node_b = doc.new_object_id();
        let mk_page = |doc: &mut Document, parent: ObjectId| {
            doc.add_object(dictionary! { "Type" => "Page", "Parent" => parent })
        };
        let p1 = mk_page(&mut doc, node_a);
        let p2 = mk_page(&mut doc, node_a);
        let p3 = doc.add_object(dictionary! { "Parent" => root });
        let p4 = mk_page(&mut doc, node_b);
        let kids_b = doc.add_object(vec![Object::Reference(p4)]);
        doc.objects.insert(
            node_a,
            Object::Dictionary(
                dictionary! { "Type" => "Pages", "Parent" => root, "Count" => 2,
                "Kids" => vec![p1.into(), p2.into()], "Rotate" => 90 },
            ),
        );
        doc.objects.insert(
            node_b,
            Object::Dictionary(dictionary! { "Parent" => root, "Count" => 7, "Kids" => kids_b }),
        );
        doc.objects.insert(
            root,
            Object::Dictionary(dictionary! { "Type" => "Pages", "Count" => 99,
            "Kids" => vec![node_a.into(), p3.into(), node_b.into(), Object::Integer(5)] }),
        );
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => root });
        doc.trailer.set("Root", catalog);
        (doc, vec![p1, p2, p3, p4])
    }

    #[test]
    fn walk_should_find_pages_in_order_through_damaged_trees() {
        let (doc, pages) = nested();
        let tree = walk(&doc).expect("walk");
        let ids: Vec<ObjectId> = tree.pages.iter().map(|p| p.id).collect();
        assert_eq!(ids, pages);
        assert_eq!(tree.nodes.len(), 3);
    }

    #[test]
    fn recount_should_fix_wrong_counts() {
        let (mut doc, _) = nested();
        let root = root_id(&doc).expect("root");
        recount(&mut doc, root);
        let count = doc
            .get_dictionary(root)
            .and_then(|d| d.get(b"Count"))
            .and_then(Object::as_i64);
        assert_eq!(count.ok(), Some(4));
    }

    #[test]
    fn removing_the_only_page_of_a_node_should_remove_the_node() {
        let (mut doc, pages) = nested();
        let tree = walk(&doc).expect("walk");
        remove_page(&mut doc, &tree.pages[3]).expect("remove");
        let tree = walk(&doc).expect("walk");
        let ids: Vec<ObjectId> = tree.pages.iter().map(|p| p.id).collect();
        assert_eq!(ids, pages[..3].to_vec());
        assert_eq!(tree.nodes.len(), 2, "empty node B should be gone");
    }

    #[test]
    fn rotation_should_be_inherited_and_normalised() {
        let (doc, pages) = nested();
        assert_eq!(effective_rotation(&doc, pages[0]), 90);
        assert_eq!(effective_rotation(&doc, pages[2]), 0);
        assert_eq!(normalise_rotation(-90.0), 270);
        assert_eq!(normalise_rotation(450.0), 90);
        assert_eq!(normalise_rotation(-720.0), 0);
        assert_eq!(normalise_rotation(f64::NAN), 0);
    }
}
