//! Media inspection: supported formats, hashing, metadata, decoding and thumbnails.

mod decode;
mod exif;
mod os;
mod video;

pub use decode::{decode_bytes, decode_image, fit_within, rotate_quarters, write_jpeg, write_preview, write_thumbnails, PREVIEW_EDGE};
pub use exif::{read_exif, ExifMetadata};
pub use video::read_video_info;

use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufReader, Read},
    path::Path,
};

/// Decoded by the `image` crate (JPEG uses libjpeg-turbo scaled decoding).
pub const NATIVE_IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "gif", "webp", "bmp", "tif", "tiff"];
/// Decoded through the operating system (WIC on Windows, ImageIO on macOS).
pub const OS_IMAGE_EXTENSIONS: &[&str] = &["heic", "heif", "avif"];
/// Camera RAW: embedded JPEG preview first, OS decoder as a fallback.
pub const RAW_EXTENSIONS: &[&str] = &[
    "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "dng", "orf", "rw2", "raf", "pef",
    "srw", "3fr", "erf", "kdc", "mrw", "iiq", "rwl",
];
pub const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mov", "m4v", "3gp", "avi", "mkv", "webm", "mts", "m2ts", "wmv"];

pub fn extension_lowercase(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
}

fn has_extension(path: &Path, list: &[&str]) -> bool {
    extension_lowercase(path).is_some_and(|ext| list.contains(&ext.as_str()))
}

pub fn is_raw(path: &Path) -> bool {
    has_extension(path, RAW_EXTENSIONS)
}

pub fn is_video(path: &Path) -> bool {
    has_extension(path, VIDEO_EXTENSIONS)
}

pub fn is_supported(path: &Path) -> bool {
    [NATIVE_IMAGE_EXTENSIONS, OS_IMAGE_EXTENSIONS, RAW_EXTENSIONS, VIDEO_EXTENSIONS]
        .iter()
        .any(|list| has_extension(path, list))
}

pub fn media_type_from_path(path: &Path) -> &'static str {
    if is_video(path) {
        "video"
    } else {
        "image"
    }
}

/// Formats the webview cannot display everywhere get a JPEG preview variant.
pub fn needs_preview(path: &Path) -> bool {
    is_raw(path) || has_extension(path, OS_IMAGE_EXTENSIONS) || has_extension(path, &["tif", "tiff"])
}

pub fn compute_sha256(path: &Path) -> Result<String, String> {
    let file = fs::File::open(path).map_err(|e| format!("Open {}: {e}", path.display()))?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|e| format!("Read {}: {e}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn sha256_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn image_extension(bytes: &[u8]) -> &'static str {
    use image::ImageFormat;
    match image::guess_format(bytes).ok() {
        Some(ImageFormat::Jpeg) => "jpg",
        Some(ImageFormat::Gif) => "gif",
        Some(ImageFormat::Bmp) => "bmp",
        Some(ImageFormat::Tiff) => "tiff",
        Some(ImageFormat::WebP) => "webp",
        _ => "png",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_formats() {
        assert!(is_supported(Path::new("a/IMG_1.HEIC")));
        assert!(is_supported(Path::new("a/DSC_1.NEF")));
        assert!(is_supported(Path::new("clip.MOV")));
        assert!(!is_supported(Path::new("notes.txt")));
        assert_eq!(media_type_from_path(Path::new("clip.mkv")), "video");
        assert!(needs_preview(Path::new("x.cr3")));
        assert!(needs_preview(Path::new("x.heic")));
        assert!(!needs_preview(Path::new("x.jpg")));
    }
}
