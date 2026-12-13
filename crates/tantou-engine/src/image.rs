//! Turning PNG and JPEG files into PDF image XObjects.

use std::io::Cursor;

use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};

use crate::EngineError;

/// Most memory the PNG decoder may use for one image.
const PNG_MEMORY_LIMIT: usize = 512 * 1024 * 1024;

/// An image XObject added to a document.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EmbeddedImage {
    /// The XObject's object id.
    pub id: ObjectId,
    /// Stored width in pixels.
    pub width: u32,
    /// Stored height in pixels.
    pub height: u32,
    /// EXIF orientation (1..=8; 1 = as stored).
    pub orientation: u8,
    /// Whether a soft mask (PDF 1.4) was written.
    pub has_soft_mask: bool,
}

impl EmbeddedImage {
    /// Width and height as the image should be seen (after EXIF orientation).
    pub(crate) fn display_size(&self) -> (f64, f64) {
        let (w, h) = (f64::from(self.width), f64::from(self.height));
        if self.orientation >= 5 {
            (h, w)
        } else {
            (w, h)
        }
    }

    /// The `cm` matrix that draws the image upright into the rectangle with
    /// lower-left corner `(x, y)`, width `w` and height `h` (user space).
    pub(crate) fn placement(&self, x: f64, y: f64, w: f64, h: f64) -> [f64; 6] {
        match self.orientation {
            2 => [-w, 0.0, 0.0, h, x + w, y],
            3 => [-w, 0.0, 0.0, -h, x + w, y + h],
            4 => [w, 0.0, 0.0, -h, x, y + h],
            5 => [0.0, -h, -w, 0.0, x + w, y + h],
            6 => [0.0, -h, w, 0.0, x, y + h],
            7 => [0.0, h, w, 0.0, x, y],
            8 => [0.0, h, -w, 0.0, x + w, y],
            _ => [w, 0.0, 0.0, h, x, y],
        }
    }
}

/// Adds a PNG or JPEG, chosen by its signature.
pub(crate) fn add_image(doc: &mut Document, data: &[u8]) -> Result<EmbeddedImage, EngineError> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        add_png(doc, data)
    } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        add_jpeg(doc, data)
    } else {
        Err(EngineError::UnsupportedImage(
            "not a PNG or JPEG signature".into(),
        ))
    }
}

/// Decodes a PNG and adds it as an 8-bit Gray/RGB image, with a DeviceGray
/// `/SMask` when it has any transparency (alpha channel or `tRNS`).
pub(crate) fn add_png(doc: &mut Document, data: &[u8]) -> Result<EmbeddedImage, EngineError> {
    if !data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(EngineError::UnsupportedImage("not a PNG".into()));
    }
    let decoded = decode_png(data)?;
    let soft_mask = match decoded.alpha {
        Some(alpha) if alpha.iter().any(|&a| a != u8::MAX) => {
            let dict = dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => decoded.width,
                "Height" => decoded.height,
                "ColorSpace" => "DeviceGray",
                "BitsPerComponent" => 8,
            };
            Some(add_compressed(doc, Stream::new(dict, alpha))?)
        }
        _ => None,
    };
    let mut dict = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Image",
        "Width" => decoded.width,
        "Height" => decoded.height,
        "ColorSpace" => if decoded.gray { "DeviceGray" } else { "DeviceRGB" },
        "BitsPerComponent" => 8,
    };
    if let Some(mask) = soft_mask {
        dict.set("SMask", Object::Reference(mask));
    }
    let id = add_compressed(doc, Stream::new(dict, decoded.color))?;
    Ok(EmbeddedImage {
        id,
        width: decoded.width,
        height: decoded.height,
        orientation: 1,
        has_soft_mask: soft_mask.is_some(),
    })
}

/// The page group given to a page that gets a soft-masked image.
///
/// A soft mask makes the page use transparency. Without a page group the
/// viewer picks the blending colour space, and some (MuPDF, so SumatraPDF)
/// then use the document's CMYK output intent, visibly shifting the colours
/// of the whole page. RGB blending keeps the page looking as it did.
pub(crate) fn transparency_group() -> Dictionary {
    dictionary! {
        "Type" => "Group",
        "S" => "Transparency",
        "CS" => "DeviceRGB",
    }
}

/// Gives `page` the RGB [`transparency_group`] unless it already has a group.
pub(crate) fn ensure_transparency_group(
    doc: &mut Document,
    page: ObjectId,
) -> Result<(), EngineError> {
    let page = doc
        .get_dictionary_mut(page)
        .map_err(crate::error::structure)?;
    if !page.has(b"Group") {
        page.set("Group", transparency_group());
    }
    Ok(())
}

fn add_compressed(doc: &mut Document, mut stream: Stream) -> Result<ObjectId, EngineError> {
    stream.compress().map_err(crate::error::structure)?;
    doc.try_add_object(stream).map_err(crate::error::structure)
}

struct DecodedPng {
    width: u32,
    height: u32,
    gray: bool,
    color: Vec<u8>,
    alpha: Option<Vec<u8>>,
}

fn decode_png(data: &[u8]) -> Result<DecodedPng, EngineError> {
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(data),
        png::Limits {
            bytes: PNG_MEMORY_LIMIT,
        },
    );
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(png_error)?;
    let size = reader
        .output_buffer_size()
        .filter(|&size| size <= PNG_MEMORY_LIMIT)
        .ok_or(EngineError::ImageTooLarge)?;
    let mut buffer = vec![0; size];
    let frame = reader.next_frame(&mut buffer).map_err(png_error)?;
    buffer.truncate(frame.buffer_size());
    if frame.bit_depth != png::BitDepth::Eight {
        return Err(EngineError::UnsupportedImage(format!(
            "unexpected PNG bit depth {:?}",
            frame.bit_depth
        )));
    }
    let (gray, color, alpha) = match frame.color_type {
        png::ColorType::Grayscale => (true, buffer, None),
        png::ColorType::Rgb => (false, buffer, None),
        png::ColorType::GrayscaleAlpha => {
            let (color, alpha) = split_alpha(&buffer, 1);
            (true, color, Some(alpha))
        }
        png::ColorType::Rgba => {
            let (color, alpha) = split_alpha(&buffer, 3);
            (false, color, Some(alpha))
        }
        png::ColorType::Indexed => {
            return Err(EngineError::UnsupportedImage(
                "palette PNG was not expanded".into(),
            ))
        }
    };
    Ok(DecodedPng {
        width: frame.width,
        height: frame.height,
        gray,
        color,
        alpha,
    })
}

/// Splits interleaved samples (`channels` colour samples + 1 alpha) into
/// colour and alpha planes.
fn split_alpha(samples: &[u8], channels: usize) -> (Vec<u8>, Vec<u8>) {
    let pixel = channels + 1;
    let pixels = samples.len() / pixel;
    let mut color = Vec::with_capacity(pixels * channels);
    let mut alpha = Vec::with_capacity(pixels);
    for chunk in samples.chunks_exact(pixel) {
        color.extend_from_slice(&chunk[..channels]);
        alpha.push(chunk[channels]);
    }
    (color, alpha)
}

fn png_error(error: png::DecodingError) -> EngineError {
    match error {
        png::DecodingError::LimitsExceeded => EngineError::ImageTooLarge,
        other => EngineError::InvalidImage(other.to_string()),
    }
}

/// What the JPEG headers say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct JpegInfo {
    pub width: u32,
    pub height: u32,
    pub components: u8,
    /// An Adobe APP14 marker is present (CMYK data is then stored inverted).
    pub adobe: bool,
    /// EXIF orientation, 1..=8.
    pub orientation: u8,
}

/// Adds a JPEG as-is with `/DCTDecode`.
pub(crate) fn add_jpeg(doc: &mut Document, data: &[u8]) -> Result<EmbeddedImage, EngineError> {
    let info = parse_jpeg(data)?;
    let color_space = match info.components {
        1 => "DeviceGray",
        3 => "DeviceRGB",
        4 => "DeviceCMYK",
        other => {
            return Err(EngineError::UnsupportedImage(format!(
                "JPEG with {other} colour components"
            )))
        }
    };
    let mut dict = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Image",
        "Width" => info.width,
        "Height" => info.height,
        "ColorSpace" => color_space,
        "BitsPerComponent" => 8,
        "Filter" => "DCTDecode",
    };
    if info.components == 4 && info.adobe {
        let decode = [1, 0, 1, 0, 1, 0, 1, 0].map(Object::Integer).to_vec();
        dict.set("Decode", decode);
    }
    let stream = Stream::new(dict, data.to_vec()).with_compression(false);
    let id = doc
        .try_add_object(stream)
        .map_err(crate::error::structure)?;
    Ok(EmbeddedImage {
        id,
        width: info.width,
        height: info.height,
        orientation: info.orientation,
        has_soft_mask: false,
    })
}

/// Reads the frame header (SOF0/1/2), the Adobe APP14 marker and the EXIF
/// orientation from a JPEG's marker segments.
pub(crate) fn parse_jpeg(data: &[u8]) -> Result<JpegInfo, EngineError> {
    if !data.starts_with(&[0xFF, 0xD8]) {
        return Err(EngineError::InvalidImage("not a JPEG".into()));
    }
    let mut frame: Option<(u8, u16, u16, u8)> = None;
    let mut adobe = false;
    let mut orientation = 1;
    let mut i = 2;
    loop {
        // Markers are 0xFF followed by a code; any 0xFF run is fill.
        while i < data.len() && data[i] != 0xFF {
            i += 1;
        }
        while i < data.len() && data[i] == 0xFF {
            i += 1;
        }
        let Some(&marker) = data.get(i) else {
            break;
        };
        i += 1;
        match marker {
            0x01 | 0xD0..=0xD8 => continue,
            0xD9 | 0xDA => break,
            _ => {}
        }
        let Some(length_bytes) = data.get(i..i + 2) else {
            break;
        };
        let length = usize::from(u16::from_be_bytes([length_bytes[0], length_bytes[1]]));
        let segment = length
            .checked_sub(2)
            .and_then(|body| data.get(i + 2..i + 2 + body))
            .ok_or_else(|| EngineError::InvalidImage("truncated JPEG segment".into()))?;
        match marker {
            0xC0..=0xC2 => {
                if segment.len() < 6 {
                    return Err(EngineError::InvalidImage("short JPEG frame header".into()));
                }
                let height = u16::from_be_bytes([segment[1], segment[2]]);
                let width = u16::from_be_bytes([segment[3], segment[4]]);
                frame.get_or_insert((segment[0], height, width, segment[5]));
            }
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                return Err(EngineError::UnsupportedImage(format!(
                    "JPEG coding process SOF{} is not supported by PDF",
                    marker - 0xC0
                )))
            }
            0xEE if segment.starts_with(b"Adobe") => adobe = true,
            0xE1 if segment.starts_with(b"Exif\0\0") => {
                if let Some(value) = exif_orientation(&segment[6..]) {
                    orientation = value;
                }
            }
            _ => {}
        }
        i += length;
    }
    let (precision, height, width, components) =
        frame.ok_or_else(|| EngineError::InvalidImage("JPEG without a frame header".into()))?;
    if precision != 8 {
        return Err(EngineError::UnsupportedImage(format!(
            "{precision}-bit JPEG"
        )));
    }
    if width == 0 || height == 0 {
        return Err(EngineError::UnsupportedImage(
            "JPEG height defined by a DNL marker".into(),
        ));
    }
    Ok(JpegInfo {
        width: u32::from(width),
        height: u32::from(height),
        components,
        adobe,
        orientation,
    })
}

/// The orientation tag (0x0112) of IFD0 in an EXIF TIFF block.
fn exif_orientation(tiff: &[u8]) -> Option<u8> {
    let little_endian = match tiff.get(0..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let read16 = |offset: usize| -> Option<u16> {
        let bytes = tiff.get(offset..offset.checked_add(2)?)?;
        let pair = [bytes[0], bytes[1]];
        Some(if little_endian {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        })
    };
    let read32 = |offset: usize| -> Option<u32> {
        let bytes = tiff.get(offset..offset.checked_add(4)?)?;
        let quad = [bytes[0], bytes[1], bytes[2], bytes[3]];
        Some(if little_endian {
            u32::from_le_bytes(quad)
        } else {
            u32::from_be_bytes(quad)
        })
    };
    if read16(2)? != 42 {
        return None;
    }
    let ifd = usize::try_from(read32(4)?).ok()?;
    let entries = usize::from(read16(ifd)?);
    for entry in 0..entries {
        let at = ifd.checked_add(2)?.checked_add(entry.checked_mul(12)?)?;
        if read16(at)? != 0x0112 {
            continue;
        }
        let value = match read16(at.checked_add(2)?)? {
            3 => read16(at.checked_add(8)?)?,
            4 => u16::try_from(read32(at.checked_add(8)?)?).ok()?,
            _ => return None,
        };
        return u8::try_from(value).ok().filter(|v| (1..=8).contains(v));
    }
    None
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Encodes a PNG with the given colour type and bit depth.
    pub(crate) fn encode_png(
        width: u32,
        height: u32,
        color: png::ColorType,
        depth: png::BitDepth,
        data: &[u8],
        palette: Option<(&[u8], &[u8])>,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, width, height);
            encoder.set_color(color);
            encoder.set_depth(depth);
            if let Some((plte, trns)) = palette {
                encoder.set_palette(plte.to_vec());
                encoder.set_trns(trns.to_vec());
            }
            let mut writer = encoder.write_header().expect("header");
            writer.write_image_data(data).expect("data");
        }
        out
    }

    /// A minimal JPEG header sequence: SOI, optional APP1/APP14, SOF, SOS, EOI.
    pub(crate) fn fake_jpeg(
        sof: u8,
        width: u16,
        height: u16,
        components: u8,
        adobe: bool,
        orientation: Option<u16>,
    ) -> Vec<u8> {
        let mut out = vec![0xFF, 0xD8];
        if let Some(value) = orientation {
            // Big-endian TIFF with one IFD0 entry.
            let mut tiff = b"MM\x00\x2A\x00\x00\x00\x08\x00\x01".to_vec();
            tiff.extend_from_slice(&[0x01, 0x12, 0x00, 0x03, 0x00, 0x00, 0x00, 0x01]);
            tiff.extend_from_slice(&value.to_be_bytes());
            tiff.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
            let mut body = b"Exif\0\0".to_vec();
            body.extend_from_slice(&tiff);
            out.extend_from_slice(&[0xFF, 0xE1]);
            out.extend_from_slice(&u16::try_from(body.len() + 2).expect("len").to_be_bytes());
            out.extend_from_slice(&body);
        }
        if adobe {
            let body = b"Adobe\x00\x64\x00\x00\x00\x00\x02";
            out.extend_from_slice(&[0xFF, 0xEE, 0x00, 14]);
            out.extend_from_slice(body);
        }
        out.extend_from_slice(&[0xFF, sof]);
        let length = 8 + 3 * u16::from(components);
        out.extend_from_slice(&length.to_be_bytes());
        out.push(8);
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&width.to_be_bytes());
        out.push(components);
        for c in 0..components {
            out.extend_from_slice(&[c + 1, 0x11, 0]);
        }
        out.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x02, 0xFF, 0xD9]);
        out
    }

    fn stream_of(doc: &Document, id: ObjectId) -> &Stream {
        doc.get_object(id)
            .and_then(Object::as_stream)
            .expect("stream")
    }

    #[test]
    fn transparent_rgba_png_should_get_a_soft_mask() {
        let mut pixels = Vec::new();
        for i in 0..4u8 {
            pixels.extend_from_slice(&[10 * i, 20, 30, if i == 0 { 0 } else { 255 }]);
        }
        let png = encode_png(
            2,
            2,
            png::ColorType::Rgba,
            png::BitDepth::Eight,
            &pixels,
            None,
        );
        let mut doc = Document::with_version("1.3");
        let image = add_png(&mut doc, &png).expect("png");
        assert!(image.has_soft_mask);
        let stream = stream_of(&doc, image.id);
        assert_eq!(
            stream
                .dict
                .get(b"ColorSpace")
                .and_then(Object::as_name)
                .ok(),
            Some(&b"DeviceRGB"[..])
        );
        assert_eq!(stream.decompressed_content().expect("content").len(), 12);
        let mask_id = stream
            .dict
            .get(b"SMask")
            .and_then(Object::as_reference)
            .expect("smask");
        let mask = stream_of(&doc, mask_id)
            .decompressed_content()
            .expect("mask");
        assert_eq!(mask, vec![0, 255, 255, 255]);
    }

    #[test]
    fn opaque_and_sixteen_bit_pngs_should_be_8_bit_without_mask() {
        let data: Vec<u8> = (0..2 * 2 * 3 * 2)
            .map(|i| u8::try_from(i * 9).expect("byte"))
            .collect();
        let png = encode_png(
            2,
            2,
            png::ColorType::Rgb,
            png::BitDepth::Sixteen,
            &data,
            None,
        );
        let mut doc = Document::with_version("1.7");
        let image = add_png(&mut doc, &png).expect("png");
        assert!(!image.has_soft_mask);
        let stream = stream_of(&doc, image.id);
        assert_eq!(
            stream
                .dict
                .get(b"BitsPerComponent")
                .and_then(Object::as_i64)
                .ok(),
            Some(8)
        );
        assert!(stream.dict.get(b"SMask").is_err());
        let opaque_rgba = encode_png(
            1,
            1,
            png::ColorType::Rgba,
            png::BitDepth::Eight,
            &[1, 2, 3, 255],
            None,
        );
        assert!(!add_png(&mut doc, &opaque_rgba).expect("png").has_soft_mask);
    }

    #[test]
    fn gray_alpha_and_palette_with_trns_pngs_should_keep_transparency() {
        let gray = encode_png(
            2,
            1,
            png::ColorType::GrayscaleAlpha,
            png::BitDepth::Eight,
            &[0, 0, 90, 255],
            None,
        );
        let mut doc = Document::with_version("1.7");
        let image = add_png(&mut doc, &gray).expect("gray");
        assert!(image.has_soft_mask);
        assert_eq!(
            stream_of(&doc, image.id)
                .dict
                .get(b"ColorSpace")
                .and_then(Object::as_name)
                .ok(),
            Some(&b"DeviceGray"[..])
        );
        let palette = encode_png(
            4,
            1,
            png::ColorType::Indexed,
            png::BitDepth::Two,
            &[0b00_01_10_11],
            Some((
                &[255, 0, 0, 0, 255, 0, 0, 0, 255, 9, 9, 9],
                &[0, 255, 255, 255],
            )),
        );
        let image = add_png(&mut doc, &palette).expect("palette");
        assert!(image.has_soft_mask);
        assert_eq!((image.width, image.height), (4, 1));
        let rgb = stream_of(&doc, image.id)
            .decompressed_content()
            .expect("rgb");
        assert_eq!(&rgb[3..6], &[0, 255, 0]);
    }

    #[test]
    fn corrupt_or_foreign_images_should_be_rejected_cleanly() {
        let mut doc = Document::with_version("1.7");
        assert!(matches!(
            add_image(&mut doc, b"GIF89a...."),
            Err(EngineError::UnsupportedImage(_))
        ));
        let mut png = encode_png(
            1,
            1,
            png::ColorType::Rgb,
            png::BitDepth::Eight,
            &[1, 2, 3],
            None,
        );
        png.truncate(png.len() - 20);
        assert!(matches!(
            add_image(&mut doc, &png),
            Err(EngineError::InvalidImage(_))
        ));
        assert!(matches!(
            add_image(&mut doc, &[0xFF, 0xD8, 0xFF, 0xE0]),
            Err(EngineError::InvalidImage(_))
        ));
        let lossless = fake_jpeg(0xC3, 8, 8, 3, false, None);
        assert!(matches!(
            add_image(&mut doc, &lossless),
            Err(EngineError::UnsupportedImage(_))
        ));
    }

    #[test]
    fn jpeg_headers_should_give_size_colour_space_and_orientation() {
        let mut doc = Document::with_version("1.7");
        let jpeg = fake_jpeg(0xC2, 640, 480, 3, false, Some(6));
        let info = parse_jpeg(&jpeg).expect("parse");
        assert_eq!(
            info,
            JpegInfo {
                width: 640,
                height: 480,
                components: 3,
                adobe: false,
                orientation: 6
            }
        );
        let image = add_jpeg(&mut doc, &jpeg).expect("add");
        assert_eq!(image.display_size(), (480.0, 640.0));
        let stream = stream_of(&doc, image.id);
        assert_eq!(stream.content, jpeg, "JPEG data must be embedded untouched");
        assert_eq!(
            stream.dict.get(b"Filter").and_then(Object::as_name).ok(),
            Some(&b"DCTDecode"[..])
        );

        let cmyk = fake_jpeg(0xC0, 10, 20, 4, true, None);
        let image = add_jpeg(&mut doc, &cmyk).expect("cmyk");
        let stream = stream_of(&doc, image.id);
        assert_eq!(
            stream
                .dict
                .get(b"ColorSpace")
                .and_then(Object::as_name)
                .ok(),
            Some(&b"DeviceCMYK"[..])
        );
        assert_eq!(
            stream
                .dict
                .get(b"Decode")
                .and_then(Object::as_array)
                .map(Vec::len)
                .ok(),
            Some(8)
        );

        let gray = fake_jpeg(0xC1, 10, 20, 1, false, None);
        let image = add_jpeg(&mut doc, &gray).expect("gray");
        assert!(stream_of(&doc, image.id).dict.get(b"Decode").is_err());
    }

    #[test]
    fn orientation_placement_should_map_the_stored_top_left_corner_correctly() {
        let image = |orientation| EmbeddedImage {
            id: (1, 0),
            width: 4,
            height: 3,
            orientation,
            has_soft_mask: false,
        };
        // Where the stored image's top-left corner (unit square (0,1)) lands
        // in a 30 x 40 box at (100, 200), for each EXIF orientation.
        let expected = [
            (1, (100.0, 240.0)),
            (2, (130.0, 240.0)),
            (3, (130.0, 200.0)),
            (4, (100.0, 200.0)),
            (5, (100.0, 240.0)),
            (6, (130.0, 240.0)),
            (7, (130.0, 200.0)),
            (8, (100.0, 200.0)),
        ];
        for (orientation, (x, y)) in expected {
            let m = image(orientation).placement(100.0, 200.0, 30.0, 40.0);
            let corner = (m[2] + m[4], m[3] + m[5]);
            assert_eq!(corner, (x, y), "orientation {orientation}");
        }
    }
}
