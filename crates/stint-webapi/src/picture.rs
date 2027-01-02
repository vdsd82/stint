//! The pixels of an image file, for the canvases that scripts draw it on.

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageReader, Limits};
use std::io::Cursor;

/// The most pixels an image may have: a photograph of 32 megapixels.
const MOST: u64 = 32_000_000;

fn decoder(bytes: &[u8]) -> Option<(impl ImageDecoder + '_, Orientation, [u32; 2])> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(MOST * 8);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MOST {
        return None;
    }
    // A camera says in the file which way up it was held.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let turned = matches!(
        orientation,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    );
    Some((decoder, orientation, if turned { [h, w] } else { [w, h] }))
}

/// How wide and how high it is drawn, from the head of the file.
pub fn size(bytes: &[u8]) -> Option<[u32; 2]> {
    decoder(bytes).map(|(_, _, size)| size)
}

/// Its pixels, as RGBA that is not premultiplied. Of an animation, the
/// first frame.
pub fn pixels(bytes: &[u8]) -> Option<([u32; 2], Vec<u8>)> {
    let (decoder, orientation, size) = decoder(bytes)?;
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    Some((size, image.into_rgba8().into_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, w, h);
        encoder.set_color(png::ColorType::Grayscale);
        let mut writer = encoder.write_header().unwrap();
        let data: Vec<u8> = (0..w * h).map(|n| n as u8 * 10).collect();
        writer.write_image_data(&data).unwrap();
        drop(writer);
        bytes
    }

    #[test]
    fn a_picture_is_read_as_rgba() {
        let file = png(3, 2);
        assert_eq!(size(&file), Some([3, 2]));
        let (size, data) = pixels(&file).unwrap();
        assert_eq!(size, [3, 2]);
        assert_eq!(data.len(), 24);
        assert_eq!(data[4..12], [10, 10, 10, 255, 20, 20, 20, 255]);
    }

    #[test]
    fn photographs_and_web_pictures_are_read() {
        let red = image::RgbImage::from_pixel(8, 6, image::Rgb([200, 20, 30]));
        let (mut jpeg, mut webp) = (Vec::new(), Vec::new());
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95)
            .encode_image(&red)
            .unwrap();
        red.write_with_encoder(image::codecs::webp::WebPEncoder::new_lossless(&mut webp))
            .unwrap();
        for file in [&jpeg, &webp] {
            let (size, data) = pixels(file).unwrap();
            assert_eq!(size, [8, 6]);
            assert!(data[0].abs_diff(200) < 4 && data[1].abs_diff(20) < 4 && data[3] == 255);
        }
        // The camera was held on its side: orientation 6 of EXIF.
        let mut turned = jpeg[..2].to_vec();
        turned.extend(b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0");
        turned.extend(b"\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0");
        turned.extend(&jpeg[2..]);
        assert_eq!(super::size(&turned), Some([6, 8]));
        assert_eq!(pixels(&turned).unwrap().0, [6, 8]);
    }

    #[test]
    fn what_is_not_a_picture_has_no_pixels() {
        let file = png(3, 2);
        for bytes in [&b""[..], b"<svg/>", b"\x89PNG\r\n\x1a\n", &file[..40]] {
            assert!(pixels(bytes).is_none(), "{bytes:?}");
        }
        assert!(size(b"GIF89a").is_none());
    }
}
