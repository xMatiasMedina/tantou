//! The engine's error type.

use thiserror::Error;

/// Everything that can go wrong while reading or writing a PDF.
///
/// The `Display` text of every variant is plain English meant to be shown to
/// the end user as-is. Technical details useful in logs are carried in the
/// variant's fields and shown by `Debug`.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum EngineError {
    /// The PDF needs a password to open: the empty user password did not work,
    /// or it uses a security handler the engine does not support.
    #[error("This PDF is password-protected.")]
    Encrypted,

    /// The input could not be read as a PDF. The field holds the parser's detail.
    #[error("This file isn't a valid PDF, or it is damaged.")]
    InvalidPdf(String),

    /// An operation referred to a page that does not exist (`page_index` is 0-based).
    #[error("Page {} doesn't exist; the document has {page_count} page(s).", .page_index.saturating_add(1))]
    PageOutOfRange {
        /// The 0-based index that was asked for.
        page_index: u32,
        /// How many pages the document had when the operation ran.
        page_count: u32,
    },

    /// A text stamp contains a character the built-in Helvetica/WinAnsi font can't draw.
    #[error("The character {0:?} can't be drawn with the built-in font.")]
    UnsupportedCharacter(char),

    /// A rotation that is not a multiple of 90 degrees.
    #[error("Pages can only be rotated in steps of 90 degrees.")]
    InvalidRotation(i32),

    /// Deleting the page would leave the document without pages.
    #[error("A PDF must keep at least one page, so the last page can't be deleted.")]
    CannotDeleteLastPage,

    /// A stamp has a matrix, font size or line height that is not a usable number.
    #[error("The stamp has an invalid size or position.")]
    InvalidStamp(String),

    /// The image is not a PNG or JPEG, or uses a variant a PDF can't embed
    /// (for example a 12-bit or arithmetic-coded JPEG).
    #[error("This image type isn't supported. Use a PNG or JPEG image.")]
    UnsupportedImage(String),

    /// The image is too large to decode in memory.
    #[error("This image is too large to add.")]
    ImageTooLarge,

    /// The image data is corrupt or truncated.
    #[error("The image couldn't be read; the file may be damaged.")]
    InvalidImage(String),

    /// One of the files passed to [`crate::append`] could not be used.
    /// `index` is its 0-based position in the `sources` slice.
    #[error("Couldn't append file {}: {error}", .index.saturating_add(1))]
    AppendSource {
        /// 0-based position of the failing source in the `sources` slice.
        index: usize,
        /// What went wrong with that source.
        #[source]
        error: Box<EngineError>,
    },

    /// A font file can't be read, parsed or embedded; the text says why.
    #[error("{0}")]
    Font(String),

    /// The chosen font has no glyph for a character of the text.
    #[error("The font {font} has no {character:?} character.")]
    CharacterNotInFont {
        /// The character.
        character: char,
        /// The font's name.
        font: String,
    },

    /// A text replacement found nothing it could change; the text says why.
    #[error("{0}")]
    TextNotReplaced(String),

    /// An edit found nothing to change; the text says why.
    #[error("{0}")]
    NothingToChange(String),

    /// Writing the output failed (not expected when writing to memory).
    #[error("The PDF couldn't be saved.")]
    Save(String),
}

impl EngineError {
    /// A stable, machine-readable name for the error kind (for example
    /// `"encrypted"`), handy for the front end to branch on. For
    /// [`EngineError::AppendSource`] it is the code of the inner error.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Encrypted => "encrypted",
            Self::InvalidPdf(_) => "invalidPdf",
            Self::PageOutOfRange { .. } => "pageOutOfRange",
            Self::UnsupportedCharacter(_) => "unsupportedCharacter",
            Self::InvalidRotation(_) => "invalidRotation",
            Self::CannotDeleteLastPage => "cannotDeleteLastPage",
            Self::InvalidStamp(_) => "invalidStamp",
            Self::UnsupportedImage(_) => "unsupportedImage",
            Self::ImageTooLarge => "imageTooLarge",
            Self::InvalidImage(_) => "invalidImage",
            Self::AppendSource { error, .. } => error.code(),
            Self::TextNotReplaced(_) => "textNotReplaced",
            Self::NothingToChange(_) => "nothingToChange",
            Self::Font(_) => "font",
            Self::CharacterNotInFont { .. } => "characterNotInFont",
            Self::Save(_) => "save",
        }
    }

    /// Shorthand for an [`EngineError::InvalidPdf`] with a detail message.
    pub(crate) fn invalid(detail: impl Into<String>) -> Self {
        Self::InvalidPdf(detail.into())
    }
}

/// Maps a lopdf error met while working on an already-loaded document.
pub(crate) fn structure(error: lopdf::Error) -> EngineError {
    EngineError::InvalidPdf(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_should_be_plain_english() {
        assert_eq!(
            EngineError::Encrypted.to_string(),
            "This PDF is password-protected."
        );
        assert_eq!(
            EngineError::PageOutOfRange {
                page_index: 4,
                page_count: 3
            }
            .to_string(),
            "Page 5 doesn't exist; the document has 3 page(s)."
        );
        assert_eq!(
            EngineError::UnsupportedCharacter('漢').to_string(),
            "The character '漢' can't be drawn with the built-in font."
        );
        let wrapped = EngineError::AppendSource {
            index: 1,
            error: Box::new(EngineError::Encrypted),
        };
        assert_eq!(
            wrapped.to_string(),
            "Couldn't append file 2: This PDF is password-protected."
        );
        assert_eq!(wrapped.code(), "encrypted");
    }
}
