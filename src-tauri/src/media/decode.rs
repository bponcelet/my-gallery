//! Decoding still images and writing thumbnails and previews.

use image::{
    codecs::jpeg::JpegEncoder, imageops::FilterType, DynamicImage, GenericImageView, ImageReader,
};
use std::{fs, io::Cursor, path::Path};

use super::{exif::ExifMetadata, extension_lowercase, is_raw, os, OS_IMAGE_EXTENSIONS};

pub const SMALL_THUMB_EDGE: u32 = 128;
pub const MEDIUM_THUMB_EDGE: u32 = 512;
/// Longest edge of the preview generated for formats the webview cannot show.
pub const PREVIEW_EDGE: u32 = 2048;
const THUMB_QUALITY: u8 = 82;
const PREVIEW_QUALITY: u8 = 86;

/// An image decoded and oriented for display. `width`/`height` are the
/// dimensions of the source as displayed, not of `image`, which may have been
/// decoded at reduced scale.
pub struct DecodedImage {
    pub image: DynamicImage,
    pub width: u32,
    pub height: u32,
}

fn apply_exif_orientation(image: DynamicImage, orientation: Option<u16>) -> DynamicImage {
    match orientation {
        Some(2) => image.fliph(),
        Some(3) => image.rotate180(),
        Some(4) => image.flipv(),
        Some(5) => image.rotate90().fliph(),
        Some(6) => image.rotate90(),
        Some(7) => image.rotate270().fliph(),
        Some(8) => image.rotate270(),
        _ => image,
    }
}

pub(super) fn oriented(image: DynamicImage, width: u32, height: u32, orientation: Option<u16>) -> DecodedImage {
    let swaps_axes = matches!(orientation, Some(5..=8));
    DecodedImage {
        image: apply_exif_orientation(image, orientation),
        width: if swaps_axes { height } else { width },
        height: if swaps_axes { width } else { height },
    }
}

/// Clockwise quarter turns (negative values rotate counter-clockwise).
pub fn rotate_quarters(image: DynamicImage, quarters: i64) -> DynamicImage {
    match quarters.rem_euclid(4) {
        1 => image.rotate90(),
        2 => image.rotate180(),
        3 => image.rotate270(),
        _ => image,
    }
}

/// Decodes a JPEG with libjpeg DCT scaling so that the result is at least
/// `target_max` on its longest edge. Returns the image and the original size.
fn decode_jpeg_scaled(path: &Path, target_max: u32) -> Result<(DynamicImage, u32, u32), String> {
    let result = std::panic::catch_unwind(|| -> Result<(DynamicImage, u32, u32), String> {
        let mut decoder =
            mozjpeg::Decompress::new_path(path).map_err(|e| format!("mozjpeg open: {e}"))?;
        let (width, height) = decoder.size();
        let max_dim = width.max(height).max(1) as f32;
        let scale = (target_max as f32 / max_dim).min(1.0);
        let numerator = ((scale * 8.0).ceil() as u8).clamp(1, 8);
        decoder.scale(numerator);
        decoder.do_fancy_upsampling(false);

        let mut started = decoder.rgb().map_err(|e| format!("mozjpeg rgb: {e}"))?;
        let pixels: Vec<u8> = started
            .read_scanlines()
            .map_err(|e| format!("mozjpeg decode: {e}"))?;
        let out_width = started.width() as u32;
        let out_height = started.height() as u32;
        started.finish().map_err(|e| format!("mozjpeg finish: {e}"))?;

        let buffer = image::RgbImage::from_raw(out_width, out_height, pixels)
            .ok_or_else(|| "mozjpeg buffer".to_string())?;
        Ok((DynamicImage::ImageRgb8(buffer), width as u32, height as u32))
    });
    match result {
        Ok(inner) => inner,
        Err(_) => Err("mozjpeg panic".to_string()),
    }
}

/// Offset just past the end of the JPEG starting at `start` (SOI), following
/// marker segments and the entropy-coded data of each scan.
fn jpeg_end(data: &[u8], start: usize) -> Option<usize> {
    let mut pos = start + 2;
    loop {
        while *data.get(pos)? != 0xFF {
            pos += 1;
        }
        while *data.get(pos + 1)? == 0xFF {
            pos += 1;
        }
        let marker = *data.get(pos + 1)?;
        match marker {
            0x00 => return None,
            0xD9 => return Some(pos + 2),
            0x01 | 0xD0..=0xD7 => pos += 2,
            _ => {
                let length = u16::from_be_bytes([*data.get(pos + 2)?, *data.get(pos + 3)?]) as usize;
                pos += 2 + length;
                if marker == 0xDA {
                    // Skip entropy-coded data up to the next real marker.
                    loop {
                        if *data.get(pos)? == 0xFF {
                            let next = *data.get(pos + 1)?;
                            if next != 0x00 && !(0xD0..=0xD7).contains(&next) && next != 0xFF {
                                break;
                            }
                            pos += 2;
                        } else {
                            pos += 1;
                        }
                    }
                }
            }
        }
    }
}

/// Embedded JPEG previews of a RAW file, largest first (by pixel count).
pub(super) fn embedded_jpegs(data: &[u8]) -> Vec<&[u8]> {
    let mut found: Vec<(&[u8], u64)> = Vec::new();
    let mut pos = 0;
    while pos + 3 <= data.len() {
        let Some(offset) = data[pos..].windows(3).position(|w| w == [0xFF, 0xD8, 0xFF]) else {
            break;
        };
        let start = pos + offset;
        let dimensions = jpeg_end(data, start).and_then(|end| {
            let candidate = &data[start..end];
            ImageReader::with_format(Cursor::new(candidate), image::ImageFormat::Jpeg)
                .into_dimensions()
                .ok()
                .map(|(w, h)| (candidate, u64::from(w) * u64::from(h)))
        });
        match dimensions {
            Some((candidate, area)) => {
                found.push((candidate, area));
                pos = start + candidate.len();
            }
            None => pos = start + 3,
        }
    }
    found.sort_by(|a, b| b.1.cmp(&a.1));
    found.into_iter().map(|(bytes, _)| bytes).collect()
}

fn decode_raw_preview(path: &Path, orientation: Option<u16>) -> Result<DecodedImage, String> {
    let data = fs::read(path).map_err(|e| format!("Read {}: {e}", path.display()))?;
    for candidate in embedded_jpegs(&data) {
        if let Ok(image) = image::load_from_memory_with_format(candidate, image::ImageFormat::Jpeg) {
            let (w, h) = image.dimensions();
            return Ok(oriented(image, w, h, orientation));
        }
    }
    Err("No embedded preview".into())
}

/// Decodes any supported still image and applies EXIF orientation.
/// `max_edge` allows a reduced-scale decode where the format supports it.
pub fn decode_image(path: &Path, exif: &ExifMetadata, max_edge: Option<u32>) -> Result<DecodedImage, String> {
    let ext = extension_lowercase(path).unwrap_or_default();
    if is_raw(path) {
        return decode_raw_preview(path, exif.orientation).or_else(|preview_err| {
            os::decode(path, max_edge).map_err(|os_err| format!("{preview_err}; {os_err}"))
        });
    }
    if OS_IMAGE_EXTENSIONS.contains(&ext.as_str()) {
        return os::decode(path, max_edge);
    }
    if ext == "jpg" || ext == "jpeg" {
        let (image, w, h) = decode_jpeg_scaled(path, max_edge.unwrap_or(u32::MAX))?;
        return Ok(oriented(image, w, h, exif.orientation));
    }
    let image = image::open(path).map_err(|e| format!("Decode {}: {e}", path.display()))?;
    let (w, h) = image.dimensions();
    Ok(oriented(image, w, h, exif.orientation))
}

/// Decodes in-memory image bytes (clipboard, webview-generated thumbnails).
pub fn decode_bytes(bytes: &[u8]) -> Result<DecodedImage, String> {
    let image = image::load_from_memory(bytes).map_err(|e| format!("Decode image: {e}"))?;
    let (width, height) = image.dimensions();
    Ok(oriented(image, width, height, None))
}

/// Downscales to fit within `max_edge` (never upscales).
pub fn fit_within(image: &DynamicImage, max_edge: u32) -> DynamicImage {
    let (w, h) = image.dimensions();
    if w <= max_edge && h <= max_edge {
        return image.clone();
    }
    image.resize(max_edge, max_edge, FilterType::Triangle)
}

/// Encodes `image` as JPEG, atomically replacing `dest`.
pub fn write_jpeg(image: &DynamicImage, dest: &Path, quality: u8) -> Result<(), String> {
    let temp = dest.with_extension("tmp");
    let file = fs::File::create(&temp).map_err(|e| format!("Create {}: {e}", temp.display()))?;
    let mut writer = std::io::BufWriter::new(file);
    JpegEncoder::new_with_quality(&mut writer, quality)
        .encode_image(&image.to_rgb8())
        .map_err(|e| format!("Encode {}: {e}", dest.display()))?;
    drop(writer);
    fs::rename(&temp, dest).map_err(|e| format!("Move {}: {e}", dest.display()))
}

/// Writes the small and medium JPEG thumbnails.
pub fn write_thumbnails(image: &DynamicImage, small: &Path, medium: &Path) -> Result<(), String> {
    let medium_image = fit_within(image, MEDIUM_THUMB_EDGE);
    write_jpeg(&medium_image, medium, THUMB_QUALITY)?;
    write_jpeg(&fit_within(&medium_image, SMALL_THUMB_EDGE), small, THUMB_QUALITY)
}

pub fn write_preview(image: &DynamicImage, dest: &Path) -> Result<(), String> {
    write_jpeg(&fit_within(image, PREVIEW_EDGE), dest, PREVIEW_QUALITY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::exif::{read_exif_bytes, tests::sample_tiff};
    use tempfile::tempdir;

    fn jpeg_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, 80)
            .encode_image(&image::RgbImage::new(width, height))
            .unwrap();
        out
    }

    #[test]
    fn thumbnails_fit_without_upscaling() -> Result<(), String> {
        let temp = tempdir().map_err(|e| e.to_string())?;
        let image = DynamicImage::ImageRgba8(image::RgbaImage::new(2000, 1000));
        let (small, medium) = (temp.path().join("s.jpg"), temp.path().join("m.jpg"));
        write_thumbnails(&image, &small, &medium)?;
        assert_eq!(image::image_dimensions(&medium).map_err(|e| e.to_string())?, (512, 256));
        assert_eq!(image::image_dimensions(&small).map_err(|e| e.to_string())?, (128, 64));

        let tiny = DynamicImage::ImageRgb8(image::RgbImage::new(40, 30));
        write_thumbnails(&tiny, &small, &medium)?;
        assert_eq!(image::image_dimensions(&medium).map_err(|e| e.to_string())?, (40, 30));
        Ok(())
    }

    #[test]
    fn orientation_and_rotation() {
        let decoded = oriented(DynamicImage::ImageRgb8(image::RgbImage::new(40, 30)), 4000, 3000, Some(6));
        assert_eq!((decoded.width, decoded.height), (3000, 4000));
        assert_eq!(decoded.image.dimensions(), (30, 40));
        let turned = rotate_quarters(decoded.image, -1);
        assert_eq!(turned.dimensions(), (40, 30));
    }

    #[test]
    fn extracts_largest_embedded_jpeg_from_raw_container() -> Result<(), String> {
        // TIFF-based RAW lookalike: EXIF header, a small and a large JPEG, raw junk.
        let mut raw = sample_tiff();
        raw.extend_from_slice(&[0xFF, 0xD8, 0xFF, 0x00, 0x13]);
        raw.extend_from_slice(&jpeg_bytes(160, 120));
        raw.extend_from_slice(&[0xAB; 64]);
        raw.extend_from_slice(&jpeg_bytes(640, 480));
        raw.extend_from_slice(&[0xCD; 64]);

        let previews = embedded_jpegs(&raw);
        assert_eq!(previews.len(), 2);
        let temp = tempdir().map_err(|e| e.to_string())?;
        let path = temp.path().join("photo.arw");
        fs::write(&path, &raw).map_err(|e| e.to_string())?;
        let exif = read_exif_bytes(&raw).unwrap_or_default();
        let decoded = decode_image(&path, &exif, None)?;
        // Orientation 6 from the RAW's IFD0 rotates the 640x480 preview.
        assert_eq!((decoded.width, decoded.height), (480, 640));
        Ok(())
    }
}
