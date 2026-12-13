//! WinAnsiEncoding (PDF Annex D; Windows code page 1252) for the built-in Helvetica font.

use crate::EngineError;

/// The WinAnsiEncoding byte for `c`, or `None` when Helvetica can't draw it
/// through that encoding (control characters included).
pub(crate) fn encode_char(c: char) -> Option<u8> {
    let code = u32::from(c);
    match code {
        // Printable ASCII, and Latin-1 (identical in code page 1252).
        0x20..=0x7E | 0xA0..=0xFF => u8::try_from(code).ok(),
        _ => match c {
            '\u{20AC}' => Some(0x80), // €
            '\u{201A}' => Some(0x82), // ‚
            '\u{0192}' => Some(0x83), // ƒ
            '\u{201E}' => Some(0x84), // „
            '\u{2026}' => Some(0x85), // …
            '\u{2020}' => Some(0x86), // †
            '\u{2021}' => Some(0x87), // ‡
            '\u{02C6}' => Some(0x88), // ˆ
            '\u{2030}' => Some(0x89), // ‰
            '\u{0160}' => Some(0x8A), // Š
            '\u{2039}' => Some(0x8B), // ‹
            '\u{0152}' => Some(0x8C), // Œ
            '\u{017D}' => Some(0x8E), // Ž
            '\u{2018}' => Some(0x91), // ‘
            '\u{2019}' => Some(0x92), // ’
            '\u{201C}' => Some(0x93), // “
            '\u{201D}' => Some(0x94), // ”
            '\u{2022}' => Some(0x95), // •
            '\u{2013}' => Some(0x96), // –
            '\u{2014}' => Some(0x97), // —
            '\u{02DC}' => Some(0x98), // ˜
            '\u{2122}' => Some(0x99), // ™
            '\u{0161}' => Some(0x9A), // š
            '\u{203A}' => Some(0x9B), // ›
            '\u{0153}' => Some(0x9C), // œ
            '\u{017E}' => Some(0x9E), // ž
            '\u{0178}' => Some(0x9F), // Ÿ
            _ => None,
        },
    }
}

/// True when every character can be drawn (line breaks `\n` and `\r` are
/// accepted because the front end splits text into lines on them).
pub(crate) fn is_encodable(text: &str) -> bool {
    text.chars()
        .all(|c| c == '\n' || c == '\r' || encode_char(c).is_some())
}

/// Encodes one line, failing on the first character that can't be drawn.
pub(crate) fn encode_line(line: &str) -> Result<Vec<u8>, EngineError> {
    line.chars()
        .map(|c| encode_char(c).ok_or(EngineError::UnsupportedCharacter(c)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spanish_and_typographic_characters_should_encode() {
        let text = "áéíóú ÁÉÍÓÚ ñÑ üÜ ¿¡ € ‘’ “” • – — … ™ ©®°";
        assert!(is_encodable(text));
        let bytes = encode_line("ñ€“”…™").expect("encodable");
        assert_eq!(bytes, vec![0xF1, 0x80, 0x93, 0x94, 0x85, 0x99]);
    }

    #[test]
    fn unsupported_characters_should_be_rejected() {
        assert!(!is_encodable("日本語"));
        assert!(!is_encodable("emoji 😀"));
        assert!(!is_encodable("tab\there"));
        assert!(matches!(
            encode_line("abc漢"),
            Err(EngineError::UnsupportedCharacter('漢'))
        ));
    }

    #[test]
    fn line_breaks_should_be_accepted_by_the_check_but_not_inside_a_line() {
        assert!(is_encodable("first line\nsecond line\r\n"));
        assert!(matches!(
            encode_line("a\nb"),
            Err(EngineError::UnsupportedCharacter('\n'))
        ));
    }
}
