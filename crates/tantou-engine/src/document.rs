//! Loading (with empty-password decryption) and saving.

use std::collections::{BTreeSet, HashSet};

use lopdf::{Document, LoadOptions, Object};

use crate::EngineError;

/// Loads a PDF from memory.
///
/// lopdf already tries the empty password, as user or owner password, which
/// opens the common "owner password only" files (bank statements, forms).
/// A document still encrypted after loading needs a real password.
pub(crate) fn load(pdf: &[u8]) -> Result<Document, EngineError> {
    load_with_password(pdf, None)
}

/// [`load`] with a user or owner password for documents that need one.
///
/// A decrypted document keeps its `encryption_state`, which [`save`] uses to
/// encrypt the output again.
pub(crate) fn load_with_password(
    pdf: &[u8],
    password: Option<&str>,
) -> Result<Document, EngineError> {
    match load_once(pdf, password) {
        // lopdf only understands an indirect `/Encrypt`; MuPDF and others
        // write the dictionary directly into the trailer.
        Err(EngineError::Encrypted) => match with_indirect_encrypt(pdf) {
            Some(patched) => load_once(&patched, password),
            None => Err(EngineError::Encrypted),
        },
        other => other,
    }
}

fn load_once(pdf: &[u8], password: Option<&str>) -> Result<Document, EngineError> {
    let loaded = match password {
        Some(password) if !password.is_empty() => {
            Document::load_mem_with_options(pdf, LoadOptions::with_password(password))
        }
        _ => Document::load_mem(pdf),
    };
    let mut doc = loaded.map_err(|error| match error {
        lopdf::Error::InvalidPassword
        | lopdf::Error::Decryption(_)
        | lopdf::Error::UnsupportedSecurityHandler(_)
        | lopdf::Error::AlreadyEncrypted => EngineError::Encrypted,
        other => EngineError::InvalidPdf(other.to_string()),
    })?;
    if doc.trailer.has(b"Encrypt") {
        return Err(EngineError::Encrypted);
    }
    make_page_tree_root_indirect(&mut doc)?;
    Ok(doc)
}

/// For a file whose trailer holds the `/Encrypt` dictionary directly, returns
/// the same bytes plus an incremental update that stores that dictionary as
/// an object and points a new trailer at it. Nothing else changes.
fn with_indirect_encrypt(pdf: &[u8]) -> Option<Vec<u8>> {
    // Cheap: while the document cannot be decrypted lopdf parses no objects.
    let doc = Document::load_mem(pdf).ok()?;
    let encrypt = doc.trailer.get(b"Encrypt").ok()?.as_dict().ok()?.clone();
    let previous_xref = last_startxref(pdf)?;
    let number = doc.max_id.checked_add(1)?;

    let mut out = Vec::with_capacity(pdf.len() + 1024);
    out.extend_from_slice(pdf);
    out.push(b'\n');
    let offset = out.len();
    out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
    write_object(&mut out, &Object::Dictionary(encrypt));
    out.extend_from_slice(b"\nendobj\n");
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 1\n0000000000 65535 f \n{number} 1\n{offset:010} 00000 n \n").as_bytes(),
    );
    let mut trailer = doc.trailer.clone();
    for key in [
        &b"XRefStm"[..],
        b"Type",
        b"W",
        b"Index",
        b"Filter",
        b"DecodeParms",
        b"Length",
    ] {
        trailer.remove(key);
    }
    trailer.set("Encrypt", Object::Reference((number, 0)));
    trailer.set("Size", i64::from(number) + 1);
    trailer.set("Prev", i64::try_from(previous_xref).ok()?);
    out.extend_from_slice(b"trailer\n");
    write_object(&mut out, &Object::Dictionary(trailer));
    out.extend_from_slice(format!("\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    Some(out)
}

/// The offset after the last `startxref` keyword.
fn last_startxref(pdf: &[u8]) -> Option<usize> {
    let tail_start = pdf.len().saturating_sub(4096);
    let tail = pdf.get(tail_start..)?;
    let at = tail.windows(9).rposition(|w| w == b"startxref")?;
    let digits: String = tail
        .get(at + 9..)?
        .iter()
        .skip_while(|b| b.is_ascii_whitespace())
        .take_while(|b| b.is_ascii_digit())
        .map(|&b| char::from(b))
        .collect();
    digits.parse().ok()
}

/// Writes `object` in PDF syntax (strings as hex, names escaped).
fn write_object(out: &mut Vec<u8>, object: &Object) {
    match object {
        Object::Null | Object::Stream(_) => out.extend_from_slice(b"null"),
        Object::Boolean(value) => out.extend_from_slice(if *value { b"true" } else { b"false" }),
        Object::Integer(value) => out.extend_from_slice(value.to_string().as_bytes()),
        Object::Real(value) => {
            out.extend_from_slice(crate::content::num(*value).as_bytes());
        }
        Object::Name(name) => write_name(out, name),
        Object::String(bytes, _) => {
            out.push(b'<');
            for byte in bytes {
                out.extend_from_slice(format!("{byte:02X}").as_bytes());
            }
            out.push(b'>');
        }
        Object::Array(items) => {
            out.push(b'[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(b' ');
                }
                write_object(out, item);
            }
            out.push(b']');
        }
        Object::Dictionary(dict) => {
            out.extend_from_slice(b"<<");
            for (key, value) in dict.iter() {
                write_name(out, key);
                out.push(b' ');
                write_object(out, value);
                out.push(b' ');
            }
            out.extend_from_slice(b">>");
        }
        Object::Reference((number, generation)) => {
            out.extend_from_slice(format!("{number} {generation} R").as_bytes());
        }
    }
}

fn write_name(out: &mut Vec<u8>, name: &[u8]) {
    out.push(b'/');
    for &byte in name {
        let delimiter = b"()<>[]{}/%#".contains(&byte);
        if byte.is_ascii_graphic() && !delimiter {
            out.push(byte);
        } else {
            out.extend_from_slice(format!("#{byte:02X}").as_bytes());
        }
    }
}

/// Some writers store the root `/Pages` dictionary directly in the catalog;
/// pages need it as an object to point their `/Parent` at.
fn make_page_tree_root_indirect(doc: &mut Document) -> Result<(), EngineError> {
    let catalog_id = doc
        .trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .map_err(|e| EngineError::invalid(format!("no document catalog: {e}")))?;
    let direct = match doc.get_dictionary(catalog_id) {
        Ok(catalog) => match catalog.get(b"Pages") {
            Ok(Object::Dictionary(pages)) => Some(pages.clone()),
            Ok(_) => None,
            Err(_) => return Err(EngineError::invalid("the catalog has no page tree")),
        },
        Err(e) => return Err(EngineError::invalid(format!("no document catalog: {e}"))),
    };
    if let Some(pages) = direct {
        let id = doc
            .try_add_object(Object::Dictionary(pages))
            .map_err(crate::error::structure)?;
        doc.get_dictionary_mut(catalog_id)
            .map_err(crate::error::structure)?
            .set("Pages", Object::Reference(id));
    }
    Ok(())
}

/// Raises the header version to at least `minimum` (e.g. `"1.4"` for soft masks).
pub(crate) fn require_version(doc: &mut Document, minimum: &str) {
    if version_number(&doc.version) < version_number(minimum) {
        doc.version = minimum.to_string();
    }
}

fn version_number(version: &str) -> f64 {
    version.trim().parse().unwrap_or(1.0)
}

/// Writes the whole document to a new buffer, encrypted again with the
/// encryption it was loaded with, if any. lopdf re-encodes the same `/Encrypt`
/// values (V, R, key length, O, U, P, crypt filters, OE, UE, Perms) and keeps
/// the trailer `/ID`, so the same passwords and permissions apply.
pub(crate) fn save(doc: &mut Document) -> Result<Vec<u8>, EngineError> {
    define_dangling_references(doc);
    if let Some(state) = doc.encryption_state.take() {
        doc.encrypt(&state)
            .map_err(|e| EngineError::Save(e.to_string()))?;
    }
    let mut out = Vec::new();
    doc.save_to(&mut out)
        .map_err(|e| EngineError::Save(e.to_string()))?;
    Ok(out)
}

/// Adds a `null` object for every object number that is referenced but not
/// defined (the source listed it as free, or not at all).
///
/// Such a reference already means `null`, but the xref table lopdf writes
/// skips undefined numbers, which some readers (MuPDF) then report as a
/// missing object. Numbers above the highest object id are left alone so the
/// trailer `/Size` stays as it was.
fn define_dangling_references(doc: &mut Document) {
    let defined: HashSet<u32> = doc.objects.keys().map(|&(number, _)| number).collect();
    let mut missing = BTreeSet::new();
    let mut pending: Vec<&Object> = doc.objects.values().collect();
    pending.extend(doc.trailer.iter().map(|(_, value)| value));
    while let Some(object) = pending.pop() {
        match object {
            Object::Reference(id) => {
                if id.0 > 0 && id.0 <= doc.max_id && !defined.contains(&id.0) {
                    missing.insert(*id);
                }
            }
            Object::Array(items) => pending.extend(items),
            Object::Dictionary(dict) => pending.extend(dict.iter().map(|(_, value)| value)),
            Object::Stream(stream) => pending.extend(stream.dict.iter().map(|(_, value)| value)),
            _ => {}
        }
    }
    let mut numbers = HashSet::new();
    for id in missing {
        // One object per number, even if several generations were referenced.
        if numbers.insert(id.0) {
            doc.objects.insert(id, Object::Null);
        }
    }
}
