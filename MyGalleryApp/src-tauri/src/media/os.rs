//! Image decoding through the operating system, for formats without a bundled
//! Rust decoder (HEIC/HEIF/AVIF, RAW without embedded preview).
//!
//! - Windows: Windows Imaging Component, using the codecs installed with the
//!   OS or from the Microsoft Store (HEIF/HEVC, AV1, Raw Image extensions).
//! - macOS: ImageIO through the built-in `sips` tool.

use std::path::Path;

use super::decode::DecodedImage;

/// Decodes `path`; `max_edge` lets the OS decoder downscale while decoding.
#[cfg(windows)]
pub fn decode(path: &Path, max_edge: Option<u32>) -> Result<DecodedImage, String> {
    wic::decode(path, max_edge).map_err(|e| {
        format!(
            "Windows could not decode {} ({e}). Installing the HEIF/HEVC or Raw Image extensions from the Microsoft Store may help.",
            path.display()
        )
    })
}

#[cfg(target_os = "macos")]
pub fn decode(path: &Path, max_edge: Option<u32>) -> Result<DecodedImage, String> {
    sips::decode(path, max_edge)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn decode(path: &Path, _max_edge: Option<u32>) -> Result<DecodedImage, String> {
    Err(format!("No decoder available for {} on this platform", path.display()))
}

#[cfg(windows)]
mod wic {
    use std::{os::windows::ffi::OsStrExt, path::Path};
    use windows::{
        core::PCWSTR,
        Win32::{
            Foundation::GENERIC_READ,
            Graphics::Imaging::{
                CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICBitmapSource,
                IWICImagingFactory, IWICPalette, WICBitmapDitherTypeNone,
                WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
                WICDecodeMetadataCacheOnDemand,
            },
            System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED},
        },
    };

    use super::super::decode::DecodedImage;

    /// Balances a successful `CoInitializeEx` on this thread.
    struct ComGuard(bool);

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    pub fn decode(path: &Path, max_edge: Option<u32>) -> windows::core::Result<DecodedImage> {
        // S_FALSE (already initialized) also needs a matching uninitialize;
        // RPC_E_CHANGED_MODE means the thread already has COM in another mode.
        let _com = ComGuard(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        unsafe {
            let factory: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let decoder = factory.CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )?;
            let frame = decoder.GetFrame(0)?;
            let (mut full_width, mut full_height) = (0u32, 0u32);
            frame.GetSize(&mut full_width, &mut full_height)?;
            let longest = full_width.max(full_height).max(1);
            let source: IWICBitmapSource = match max_edge {
                Some(edge) if edge < longest => {
                    let scale = f64::from(edge) / f64::from(longest);
                    let scaler = factory.CreateBitmapScaler()?;
                    scaler.Initialize(
                        &frame,
                        ((f64::from(full_width) * scale).round() as u32).max(1),
                        ((f64::from(full_height) * scale).round() as u32).max(1),
                        WICBitmapInterpolationModeFant,
                    )?;
                    scaler.into()
                }
                _ => frame.into(),
            };
            let converter = factory.CreateFormatConverter()?;
            converter.Initialize(
                &source,
                &GUID_WICPixelFormat32bppRGBA,
                WICBitmapDitherTypeNone,
                None::<&IWICPalette>,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            let (mut width, mut height) = (0u32, 0u32);
            converter.GetSize(&mut width, &mut height)?;
            let stride = width * 4;
            let mut pixels = vec![0u8; stride as usize * height as usize];
            converter.CopyPixels(std::ptr::null(), stride, &mut pixels)?;
            let image = image::RgbaImage::from_raw(width, height, pixels)
                .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
            // WIC applies container transforms (HEIF `irot`/`imir`) itself; keep
            // the reported full size consistent with the decoded orientation.
            if (width > height) != (full_width > full_height) && width != height {
                std::mem::swap(&mut full_width, &mut full_height);
            }
            Ok(DecodedImage {
                image: image::DynamicImage::ImageRgba8(image),
                width: full_width,
                height: full_height,
            })
        }
    }
}

#[cfg(target_os = "macos")]
mod sips {
    use std::{
        path::Path,
        process::Command,
        sync::atomic::{AtomicU64, Ordering},
    };

    use super::super::{decode::DecodedImage, exif::read_exif};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    /// Converts to a temporary JPEG with `sips`, then decodes that JPEG using
    /// the orientation `sips` recorded in it.
    pub fn decode(path: &Path, max_edge: Option<u32>) -> Result<DecodedImage, String> {
        let out = std::env::temp_dir().join(format!(
            "mygallery-{}-{}.jpg",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let status = Command::new("sips")
            .args(["-s", "format", "jpeg", "-s", "formatOptions", "92"])
            .arg(path)
            .arg("--out")
            .arg(&out)
            .output()
            .map_err(|e| format!("Run sips: {e}"))?;
        let result = if status.status.success() {
            let exif = read_exif(&out).unwrap_or_default();
            super::super::decode::decode_image(&out, &exif, max_edge)
        } else {
            Err(format!(
                "sips could not convert {}: {}",
                path.display(),
                String::from_utf8_lossy(&status.stderr).trim()
            ))
        };
        let _ = std::fs::remove_file(&out);
        result
    }
}
