//! Tantou's glass. Windows draws acrylic behind the window (whatever is behind
//! it, blurred); the page lays a shade of black and the user's Start-menu
//! accent over that, as Windows does for Start and the taskbar. The title bar,
//! which Windows draws, gets the same mix as one solid colour, so the two read
//! as one surface.

use serde::Serialize;

/// Black over the backdrop, in percent: dark smoked glass. Bright windows behind
/// come through dimmed, still in view, and never wash out the white text.
const SHADE_PERCENT: u16 = 75;
/// The accent over the shade, in percent: just a hint of colour, not a coat of paint.
const TINT_PERCENT: u16 = 4;

/// What Windows paints behind the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backdrop {
    /// Acrylic behind the active window.
    Acrylic,
    /// Acrylic behind an inactive window, which Windows flattens to one colour.
    AcrylicInactive,
    /// No acrylic: a black window.
    Solid,
}

impl Backdrop {
    /// Grey level of the backdrop, measured in Windows 11 dark mode: acrylic over
    /// a dark desktop settles near 70, its flat inactive fill near 87.
    fn grey(self) -> u16 {
        match self {
            Self::Acrylic => 70,
            Self::AcrylicInactive => 87,
            Self::Solid => 0,
        }
    }
}

/// The glass layers as the page paints them, in CSS.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct GlassColors {
    shade: String,
    tint: Option<String>,
}

/// The page's glass for `tint`; without one the glass stays neutral.
pub fn css(tint: Option<[u8; 3]>) -> GlassColors {
    GlassColors {
        shade: format!("rgb(0 0 0 / {SHADE_PERCENT}%)"),
        tint: tint.map(|[r, g, b]| format!("rgb({r} {g} {b} / {TINT_PERCENT}%)")),
    }
}

/// The glass over `backdrop` as one solid colour, for the title bar.
pub fn caption(tint: Option<[u8; 3]>, backdrop: Backdrop) -> [u8; 3] {
    let shaded = backdrop.grey() * (100 - SHADE_PERCENT) / 100;
    let Some(tint) = tint else {
        return [u8::try_from(shaded).unwrap_or(u8::MAX); 3];
    };
    tint.map(|channel| {
        let mixed = (u16::from(channel) * TINT_PERCENT + shaded * (100 - TINT_PERCENT)) / 100;
        u8::try_from(mixed).unwrap_or(u8::MAX)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Option<[u8; 3]> = Some([170, 58, 55]);

    #[test]
    fn caption_should_mix_the_tint_into_shaded_acrylic() {
        assert_eq!(caption(RED, Backdrop::Acrylic), [23, 18, 18]);
    }

    #[test]
    fn caption_should_lighten_when_windows_flattens_the_glass() {
        assert_eq!(caption(RED, Backdrop::AcrylicInactive), [26, 22, 22]);
    }

    #[test]
    fn caption_should_be_the_tint_over_black_without_acrylic() {
        assert_eq!(caption(RED, Backdrop::Solid), [6, 2, 2]);
    }

    #[test]
    fn caption_should_stay_grey_without_a_tint() {
        assert_eq!(caption(None, Backdrop::Acrylic), [17, 17, 17]);
    }

    #[test]
    fn css_should_give_the_tint_its_strength() {
        assert_eq!(css(RED).tint.as_deref(), Some("rgb(170 58 55 / 4%)"));
    }
}
