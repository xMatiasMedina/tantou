//! Content-stream helpers: number formatting, and a light lexer that measures
//! how existing page content leaves the graphics-state stack.

/// Formats a finite number for a content stream: fixed notation (PDF has no
/// exponent syntax), at most five decimals, no trailing zeros, never `-0`.
pub(crate) fn num(value: f64) -> String {
    let mut text = format!("{value:.5}");
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    if text == "-0" {
        text = "0".to_string();
    }
    text
}

/// The six numbers of a matrix, space-separated.
pub(crate) fn matrix(m: &[f64; 6]) -> String {
    m.iter().map(|v| num(*v)).collect::<Vec<_>>().join(" ")
}

/// How a content stream (or a page's sequence of streams) uses `q`/`Q` and `BT`/`ET`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct StackBalance {
    /// Current `q` depth relative to the start.
    depth: i64,
    /// Lowest depth reached (0, or negative when the content restores more
    /// than it saved).
    min_depth: i64,
    /// The content ends inside a `BT` … `ET` text object.
    in_text_object: bool,
}

impl StackBalance {
    /// Number of `q` to put before the original content so that none of its
    /// `Q` can pop past our save.
    pub(crate) fn prefix_saves(&self) -> usize {
        usize::try_from(1 - self.min_depth).unwrap_or(1)
    }

    /// Number of `Q` needed after the original content to get back to the
    /// page's initial graphics state.
    pub(crate) fn suffix_restores(&self) -> usize {
        usize::try_from(1 - self.min_depth + self.depth).unwrap_or(1)
    }

    /// Whether an `ET` is needed to close a text object left open.
    pub(crate) fn ends_in_text_object(&self) -> bool {
        self.in_text_object
    }

    /// Feeds one content stream; streams of a page are fed in order.
    pub(crate) fn feed(&mut self, data: &[u8]) {
        let n = data.len();
        let mut i = 0;
        while i < n {
            let byte = data[i];
            if is_white(byte) {
                i += 1;
                continue;
            }
            match byte {
                b'%' => {
                    while i < n && data[i] != b'\n' && data[i] != b'\r' {
                        i += 1;
                    }
                }
                b'(' => i = skip_literal_string(data, i),
                b'<' => {
                    if data.get(i + 1) == Some(&b'<') {
                        i += 2;
                    } else {
                        while i < n && data[i] != b'>' {
                            i += 1;
                        }
                        i += 1;
                    }
                }
                b'>' => i += if data.get(i + 1) == Some(&b'>') { 2 } else { 1 },
                b'[' | b']' | b'{' | b'}' | b')' => i += 1,
                b'/' => {
                    i += 1;
                    while i < n && is_regular(data[i]) {
                        i += 1;
                    }
                }
                _ => {
                    let start = i;
                    while i < n && is_regular(data[i]) {
                        i += 1;
                    }
                    match &data[start..i] {
                        b"q" => self.depth += 1,
                        b"Q" => {
                            self.depth -= 1;
                            self.min_depth = self.min_depth.min(self.depth);
                        }
                        b"BT" => self.in_text_object = true,
                        b"ET" => self.in_text_object = false,
                        b"ID" => i = skip_inline_image_data(data, i),
                        _ => {}
                    }
                }
            }
        }
    }
}

fn is_white(byte: u8) -> bool {
    matches!(byte, 0 | 9 | 10 | 12 | 13 | 32)
}

fn is_delimiter(byte: u8) -> bool {
    matches!(
        byte,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

fn is_regular(byte: u8) -> bool {
    !is_white(byte) && !is_delimiter(byte)
}

/// Returns the index just past the literal string starting at `start` (`(`).
fn skip_literal_string(data: &[u8], start: usize) -> usize {
    let mut depth = 0usize;
    let mut i = start;
    while i < data.len() {
        match data[i] {
            b'\\' => {
                i += 2;
                continue;
            }
            b'(' => depth += 1,
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    data.len()
}

/// Returns the index just past the `EI` that ends inline image data starting
/// after the `ID` operator at `after_id`.
fn skip_inline_image_data(data: &[u8], after_id: usize) -> usize {
    // One white-space byte follows `ID`, then the binary data.
    let mut i = after_id + 1;
    while i + 1 < data.len() {
        if data[i] == b'E'
            && data[i + 1] == b'I'
            && is_white(data[i - 1])
            && data
                .get(i + 2)
                .is_none_or(|&b| is_white(b) || is_delimiter(b))
        {
            return i + 2;
        }
        i += 1;
    }
    data.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn balance(parts: &[&[u8]]) -> StackBalance {
        let mut balance = StackBalance::default();
        for part in parts {
            balance.feed(part);
        }
        balance
    }

    #[test]
    fn numbers_should_never_use_exponents() {
        assert_eq!(num(1e-7), "0");
        assert_eq!(num(-1e-9), "0");
        assert_eq!(num(6.123e-17), "0");
        assert_eq!(num(12.0), "12");
        assert_eq!(num(-0.5), "-0.5");
        assert_eq!(num(595.276), "595.276");
        assert_eq!(num(1.0 / 3.0), "0.33333");
        assert_eq!(num(1e12), "1000000000000");
        assert_eq!(
            matrix(&[1.0, 0.0, 0.0, 1.0, 72.5, 700.25]),
            "1 0 0 1 72.5 700.25"
        );
    }

    #[test]
    fn balanced_content_should_need_one_save_and_one_restore() {
        let b = balance(&[b"q 1 0 0 1 5 5 cm 0 0 m 10 10 l S Q BT /F1 12 Tf (x) Tj ET"]);
        assert_eq!((b.prefix_saves(), b.suffix_restores()), (1, 1));
        assert!(!b.ends_in_text_object());
    }

    #[test]
    fn unclosed_saves_should_be_restored() {
        let b = balance(&[b"q 2 0 0 2 0 0 cm q", b"1 0 0 1 9 9 cm"]);
        assert_eq!((b.prefix_saves(), b.suffix_restores()), (1, 3));
    }

    #[test]
    fn extra_restores_should_get_extra_saves() {
        let b = balance(&[b"Q Q 2 0 0 2 0 0 cm"]);
        assert_eq!((b.prefix_saves(), b.suffix_restores()), (3, 1));
    }

    #[test]
    fn operators_inside_strings_comments_and_inline_images_should_be_ignored() {
        let content: &[u8] =
            b"BT (q \\) Q ( q ) Q) Tj <51> Tj ET % Q Q q\nBI /W 4 /H 1 /BPC 8 /CS /G ID \x00Q q\x51 EI Q q";
        let b = balance(&[content]);
        // Only the trailing "Q q" count: depth -1 then 0.
        assert_eq!((b.prefix_saves(), b.suffix_restores()), (2, 2));
    }

    #[test]
    fn open_text_object_should_be_reported() {
        let b = balance(&[b"BT /F1 9 Tf (open) Tj"]);
        assert!(b.ends_in_text_object());
    }
}
