//! The window icon in the user's accent colour, matching the logo on the hub
//! (see `logoRotation` in src/glass.ts, which turns the logo the same way).

/// The logo's own red: the median hue of its coloured pixels.
const LOGO_HUE: f32 = 3.0;

/// How far to turn the icon's hues so its red becomes `tint`; 0 for no tint or a
/// greyish accent with no clear hue.
pub fn rotation(tint: Option<[u8; 3]>) -> f32 {
    let Some([r, g, b]) = tint else { return 0.0 };
    let (hue, saturation, _) = hsv(r, g, b);
    if saturation < 0.2 {
        return 0.0;
    }
    (hue - LOGO_HUE + 540.0).rem_euclid(360.0) - 180.0
}

/// Turns the hue of every coloured pixel of an RGBA image by `degrees`, keeping
/// saturation and brightness, so the turned colour is as strong as the red was.
pub fn recolour(rgba: &mut [u8], degrees: f32) {
    if degrees.abs() < 1.5 {
        return;
    }
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let (hue, saturation, value) = hsv(pixel[0], pixel[1], pixel[2]);
        if saturation == 0.0 {
            continue;
        }
        let [r, g, b] = rgb((hue + degrees).rem_euclid(360.0), saturation, value);
        pixel[..3].copy_from_slice(&[r, g, b]);
    }
}

fn hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let [r, g, b] = [r, g, b].map(|c| f32::from(c) / 255.0);
    let max = r.max(g).max(b);
    let chroma = max - r.min(g).min(b);
    if chroma == 0.0 {
        return (0.0, 0.0, max);
    }
    let sector = if max == r {
        ((g - b) / chroma).rem_euclid(6.0)
    } else if max == g {
        (b - r) / chroma + 2.0
    } else {
        (r - g) / chroma + 4.0
    };
    (sector * 60.0, chroma / max, max)
}

fn rgb(hue: f32, saturation: f32, value: f32) -> [u8; 3] {
    let chroma = value * saturation;
    let x = chroma * (1.0 - ((hue / 60.0).rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match (hue / 60.0) as u8 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let m = value - chroma;
    [r, g, b].map(|c| ((c + m) * 255.0).round().clamp(0.0, 255.0) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_should_be_zero_without_a_tint() {
        assert_eq!(rotation(None), 0.0);
    }

    #[test]
    fn rotation_should_be_zero_for_a_grey_accent() {
        assert_eq!(rotation(Some([120, 120, 120])), 0.0);
    }

    #[test]
    fn rotation_should_turn_red_towards_windows_blue() {
        assert!((rotation(Some([0, 120, 215])) + 156.5).abs() < 1.0);
    }

    #[test]
    fn recolour_should_turn_red_into_blue_at_full_strength() {
        let mut pixel = [200, 0, 0, 255];
        recolour(&mut pixel, 240.0);
        assert_eq!(pixel, [0, 0, 200, 255]);
    }

    #[test]
    fn recolour_should_leave_greys_and_alpha_alone() {
        let mut pixel = [90, 90, 90, 17];
        recolour(&mut pixel, 120.0);
        assert_eq!(pixel, [90, 90, 90, 17]);
    }
}
