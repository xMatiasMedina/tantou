//! PDF writing engine for Tantou.
//!
//! Every function takes the bytes of a complete PDF and returns the bytes of
//! a complete new PDF; nothing is changed in place. An encrypted document is
//! written back with the encryption it was opened with (same algorithm, key,
//! permissions and file `/ID`), so it keeps needing the same password.
//!
//! Coordinates in [`TextStamp`], [`ImageStamp`] and [`InkStamp`] are in the page's default
//! user space (PDF points, origin at the bottom-left of the unrotated page,
//! *including* any non-zero `/MediaBox` origin). `/Rotate` does not change
//! user space, so the front end must fold the page rotation into the matrix.

mod annot;
mod append;
mod content;
mod document;
mod edit;
mod error;
mod image;
mod ops;
mod pagetree;
mod replace;
mod winansi;

pub use error::EngineError;
pub use ops::{AppendSource, EditOp, HighlightStamp, ImageStamp, InkStamp, InsertAt, TextStamp};

/// Number of pages.
///
/// # Errors
/// [`EngineError::Encrypted`] when a password is needed,
/// [`EngineError::InvalidPdf`] when the bytes are not a readable PDF.
pub fn page_count(pdf: &[u8]) -> Result<u32, EngineError> {
    let doc = document::load(pdf)?;
    let tree = pagetree::walk(&doc)?;
    u32::try_from(tree.pages.len()).map_err(|_| EngineError::invalid("too many pages"))
}

/// Applies `ops` in order and returns a complete new PDF.
///
/// Stamps never alter existing content: each touched page's original content
/// is wrapped in a saved graphics state once, and the stamps are drawn after
/// it from the page's initial state.
///
/// # Errors
/// Loading errors as in [`page_count`], plus the per-op errors
/// ([`EngineError::PageOutOfRange`], [`EngineError::UnsupportedCharacter`],
/// [`EngineError::InvalidRotation`], [`EngineError::CannotDeleteLastPage`],
/// [`EngineError::InvalidStamp`] and the image errors). Nothing is returned
/// if any op fails.
pub fn apply_edits(pdf: &[u8], ops: &[EditOp]) -> Result<Vec<u8>, EngineError> {
    apply_edits_with_password(pdf, ops, None)
}

/// [`apply_edits`] for a document that may need a password.
///
/// `password` may be the user or the owner password; it is ignored when the
/// document is not encrypted. An encrypted document is re-encrypted on save
/// exactly as it was (algorithm, key, permissions, `/ID`).
///
/// # Errors
/// As [`apply_edits`]; [`EngineError::Encrypted`] when the password is
/// missing or wrong.
pub fn apply_edits_with_password(
    pdf: &[u8],
    ops: &[EditOp],
    password: Option<&str>,
) -> Result<Vec<u8>, EngineError> {
    let mut doc = document::load_with_password(pdf, password)?;
    let mut editor = edit::Editor::new(&mut doc)?;
    for op in ops {
        editor.apply(op)?;
    }
    editor.finish()?;
    document::save(&mut doc)
}

/// Appends `sources` (in order) after the last page and returns a complete
/// new PDF. The base document keeps its catalog (forms, outlines, metadata).
///
/// # Errors
/// Loading errors for the base document; a failing source is reported as
/// [`EngineError::AppendSource`] with its index.
pub fn append(pdf: &[u8], sources: &[AppendSource]) -> Result<Vec<u8>, EngineError> {
    append_with_password(pdf, sources, None)
}

/// [`append`] for a base document that may need a password (user or owner
/// password; ignored when the base is not encrypted). The result is
/// re-encrypted like the base, so the appended pages are protected too.
/// Encrypted sources still open only with an empty user password.
///
/// # Errors
/// As [`append`]; [`EngineError::Encrypted`] when the base document's
/// password is missing or wrong.
pub fn append_with_password(
    pdf: &[u8],
    sources: &[AppendSource],
    password: Option<&str>,
) -> Result<Vec<u8>, EngineError> {
    insert_with_password(pdf, sources, InsertAt::End, password)
}

/// [`append_with_password`] with a choice of where the pages go: before the
/// first page or after the last one. Sources keep their order either way.
///
/// # Errors
/// As [`append_with_password`].
pub fn insert_with_password(
    pdf: &[u8],
    sources: &[AppendSource],
    at: InsertAt,
    password: Option<&str>,
) -> Result<Vec<u8>, EngineError> {
    let mut doc = document::load_with_password(pdf, password)?;
    append::insert_all(&mut doc, sources, at)?;
    document::save(&mut doc)
}

/// True when every character can be drawn with built-in Helvetica +
/// WinAnsiEncoding. Line breaks (`\n`, `\r`) are accepted so a whole text box
/// can be checked before it is split into [`TextStamp::lines`].
pub fn is_winansi_encodable(text: &str) -> bool {
    winansi::is_encodable(text)
}

#[cfg(test)]
mod tests;
