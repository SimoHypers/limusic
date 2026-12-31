//! A profile picture out of any picture file: upright, square, 256 px, a JPEG small enough for the
//! server. Made again from its pixels, so nothing else in the file goes along (a phone writes where
//! a picture was taken into it).

use std::io::Cursor;
use std::path::Path;

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder as _, ImageReader, Limits, Rgb, RgbImage};
use limusic_core::friends::{PHOTO_MAX_BYTES, PHOTO_SIDE};

/// Larger than any camera's file.
const FILE_MAX: u64 = 60 * 1024 * 1024;

pub(super) fn from_file(path: &Path) -> Option<Vec<u8>> {
    if std::fs::metadata(path).ok()?.len() > FILE_MAX {
        return None;
    }
    make(&std::fs::read(path).ok()?)
}

fn make(file: &[u8]) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(file)).with_guessed_format().ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(20_000);
    limits.max_image_height = Some(20_000);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let turn = decoder.orientation().ok()?;
    let mut art = DynamicImage::from_decoder(decoder).ok()?;
    art.apply_orientation(turn);

    let (w, h) = (art.width(), art.height());
    let side = w.min(h);
    // The middle of a wide one. A tall one is mostly of a person, whose face is above it.
    let square = art.crop_imm((w - side) / 2, (h - side) / 3, side, side);
    let small = square.resize_exact(PHOTO_SIDE, PHOTO_SIDE, FilterType::CatmullRom).into_rgba8();
    // A JPEG has no transparency: white behind it, as every viewer shows one.
    let flat = RgbImage::from_fn(PHOTO_SIDE, PHOTO_SIDE, |x, y| {
        let [r, g, b, a] = small.get_pixel(x, y).0.map(u32::from);
        Rgb([r, g, b].map(|c| ((c * a + 255 * (255 - a)) / 255) as u8))
    });
    [88, 75, 60, 40].into_iter().find_map(|quality| {
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, quality).encode_image(&flat).ok()?;
        (out.len() <= PHOTO_MAX_BYTES).then_some(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(art: &RgbImage) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        art.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    use limusic_core::friends::is_photo;

    #[test]
    fn any_picture_becomes_a_small_square() {
        // Noise is the worst there is to fit into 48 KB.
        let mut n = 1u32;
        let noise = RgbImage::from_fn(900, 400, |_, _| {
            n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            Rgb([(n >> 8) as u8, (n >> 16) as u8, (n >> 24) as u8])
        });
        let jpeg = make(&png(&noise)).unwrap();
        assert!(jpeg.len() <= PHOTO_MAX_BYTES, "{}", jpeg.len());
        assert!(is_photo(&jpeg), "what the server takes");
        let back = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((back.width(), back.height()), (PHOTO_SIDE, PHOTO_SIDE));
        // Tiny ones grow, and what is no picture is refused.
        assert!(make(&png(&RgbImage::new(3, 9))).is_some());
        assert!(make(b"%PDF-1.7").is_none());
    }

    #[test]
    fn where_it_was_taken_stays_home() {
        let mut jpeg = Vec::new();
        JpegEncoder::new(&mut jpeg).encode_image(&RgbImage::new(64, 64)).unwrap();
        // An Exif block after the first marker, turned a quarter, with a place in it.
        let mut exif =
            b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0".to_vec();
        exif.extend(b"GPS 48.85 N");
        let len = (exif.len() as u16 + 2).to_be_bytes();
        let with: Vec<u8> = [&jpeg[..2], &[0xff, 0xe1], &len, &exif, &jpeg[2..]].concat();
        let made = make(&with).unwrap();
        assert!(!made.windows(3).any(|w| w == b"GPS") && !made.windows(4).any(|w| w == b"Exif"));
    }
}
