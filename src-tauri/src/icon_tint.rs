//! The window icon in the user's accent colour, matching the logo on the hub
//! (see `logoRotation` in src/glass.ts, which turns the logo the same way).

/// The logo's own red: the median hue of its coloured pixels.
const LOGO_HUE: f32 = 3.0;
/// How much the recoloured icon's darkest colours are brightened (0 to 1).
const DARK_LIFT: f32 = 0.12;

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
        // The darkest fur is lifted a little so the silhouette still reads on a dark
        // taskbar tinted with the same colour.
        let value = DARK_LIFT + (1.0 - DARK_LIFT) * value;
        let [r, g, b] = rgb((hue + degrees).rem_euclid(360.0), saturation, value);
        pixel[..3].copy_from_slice(&[r, g, b]);
    }
}

/// The PNG image stored in an `.ico` for `size`: the exact frame if there is one (the
/// small frames are drawn for their size, filling the square), else the smallest larger
/// frame, to be shrunk. Returns the PNG bytes and that frame's width.
pub fn ico_frame(ico: &[u8], size: u32) -> Option<(&[u8], u32)> {
    let count = usize::from(u16::from_le_bytes(ico.get(4..6)?.try_into().ok()?));
    let mut best: Option<(&[u8], u32)> = None;
    for i in 0..count {
        let entry = ico.get(6 + 16 * i..22 + 16 * i)?;
        let width = if entry[0] == 0 {
            256
        } else {
            u32::from(entry[0])
        };
        let len = u32::from_le_bytes(entry[8..12].try_into().ok()?) as usize;
        let offset = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
        let data = ico.get(offset..offset + len)?;
        if !data.starts_with(b"\x89PNG") || width < size {
            continue;
        }
        if best.is_none_or(|(_, w)| width < w) {
            best = Some((data, width));
        }
    }
    best
}

/// Shrinks a square RGBA image to `size` x `size`, averaging each source area (with
/// alpha weighting, so transparent pixels don't darken the edges).
pub fn shrink(rgba: &[u8], from: u32, size: u32) -> Vec<u8> {
    let (from, size) = (from as usize, size.max(1) as usize);
    let mut out = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let (y0, y1) = (
                y * from / size,
                ((y + 1) * from / size).max(y * from / size + 1),
            );
            let (x0, x1) = (
                x * from / size,
                ((x + 1) * from / size).max(x * from / size + 1),
            );
            let mut sum = [0f32; 4];
            for sy in y0..y1.min(from) {
                for sx in x0..x1.min(from) {
                    let i = (sy * from + sx) * 4;
                    let a = f32::from(rgba[i + 3]);
                    for c in 0..3 {
                        sum[c] += f32::from(rgba[i + c]) * a;
                    }
                    sum[3] += a;
                }
            }
            let count = ((y1.min(from) - y0) * (x1.min(from) - x0)) as f32;
            let o = (y * size + x) * 4;
            if sum[3] > 0.0 {
                for c in 0..3 {
                    out[o + c] = (sum[c] / sum[3]).round() as u8;
                }
            }
            out[o + 3] = (sum[3] / count).round() as u8;
        }
    }
    out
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
        assert_eq!(pixel, [0, 0, 207, 255]);
    }

    const ICON: &[u8] = include_bytes!("../icons/icon.ico");

    #[test]
    fn ico_frame_should_pick_the_exact_size() {
        assert_eq!(ico_frame(ICON, 48).map(|(_, w)| w), Some(48));
    }

    #[test]
    fn ico_frame_should_fall_back_to_the_next_larger_frame() {
        assert_eq!(ico_frame(ICON, 36).map(|(_, w)| w), Some(40));
    }

    #[test]
    fn ico_frame_should_give_nothing_above_the_largest_frame() {
        assert!(ico_frame(ICON, 300).is_none());
    }

    #[test]
    fn shrink_should_average_a_two_by_two_block() {
        let rgba = [200, 0, 0, 255, 0, 0, 0, 0, 200, 0, 0, 255, 0, 0, 0, 0];
        assert_eq!(shrink(&rgba, 2, 1), vec![200, 0, 0, 128]);
    }

    #[test]
    fn recolour_should_leave_greys_and_alpha_alone() {
        let mut pixel = [90, 90, 90, 17];
        recolour(&mut pixel, 120.0);
        assert_eq!(pixel, [90, 90, 90, 17]);
    }
}
