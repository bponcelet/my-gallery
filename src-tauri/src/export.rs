//! Exporting assets to a folder, as unmodified originals or as rendered
//! "current versions" (rotation applied, resized, re-encoded).

use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::{media, models::TaskReport, sync};

#[derive(Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ExportKind {
    /// Byte-for-byte copy of the original file.
    Original,
    /// Rendered image with the library's edits (rotation) applied.
    Current,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    #[default]
    Jpeg,
    Png,
}

#[derive(Deserialize, Clone, PartialEq, Debug)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExportNaming {
    /// Original file name.
    Original,
    /// Title when set, otherwise the original file name.
    Title,
    /// `<prefix>001`, `<prefix>002`… in timeline order.
    Sequential { prefix: String },
}

#[derive(Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ExportSubfolders {
    None,
    /// `YYYY/MM` from the capture date.
    ByMonth,
}

fn default_quality() -> u8 {
    90
}

#[derive(Deserialize, Clone, Debug)]
pub struct ExportOptions {
    pub destination: String,
    pub kind: ExportKind,
    #[serde(default)]
    pub format: ExportFormat,
    /// Longest edge in pixels for rendered exports (`None` keeps full size).
    #[serde(default)]
    pub max_edge: Option<u32>,
    #[serde(default = "default_quality")]
    pub quality: u8,
    pub naming: ExportNaming,
    pub subfolders: ExportSubfolders,
}

struct ExportItem {
    id: i64,
    file_name: String,
    title: Option<String>,
    media_type: String,
    rotation: i64,
    sort_key: String,
}

fn load_items(conn: &Connection, asset_ids: &[i64]) -> Result<Vec<ExportItem>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, file_name, title, COALESCE(media_type, 'image'), rotation,
                    COALESCE(captured_at, imported_at, '')
             FROM assets WHERE id = ?1",
        )
        .map_err(|e| format!("Prepare export: {e}"))?;
    let mut items = Vec::with_capacity(asset_ids.len());
    for asset_id in asset_ids {
        let item = stmt
            .query_row([asset_id], |row| {
                Ok(ExportItem {
                    id: row.get(0)?,
                    file_name: row.get(1)?,
                    title: row.get(2)?,
                    media_type: row.get(3)?,
                    rotation: row.get(4)?,
                    sort_key: row.get(5)?,
                })
            })
            .optional()
            .map_err(|e| format!("Read asset {asset_id}: {e}"))?;
        items.extend(item);
    }
    items.sort_by(|a, b| a.sort_key.cmp(&b.sort_key));
    Ok(items)
}

/// Replaces characters that are invalid in Windows or macOS file names.
pub(crate) fn sanitize(stem: &str) -> String {
    let cleaned: String = stem
        .chars()
        .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c })
        .collect();
    let trimmed = cleaned.trim().trim_end_matches('.').trim();
    if trimmed.is_empty() {
        "photo".into()
    } else {
        trimmed.chars().take(180).collect()
    }
}

/// `folder/stem.ext`, or `folder/stem (n).ext` if that already exists.
pub(crate) fn unique_path(folder: &Path, stem: &str, ext: &str) -> PathBuf {
    let candidate = folder.join(format!("{stem}.{ext}"));
    if !candidate.exists() {
        return candidate;
    }
    (1..)
        .map(|n| folder.join(format!("{stem} ({n}).{ext}")))
        .find(|path| !path.exists())
        .expect("unbounded search")
}

fn target_folder(destination: &Path, subfolders: ExportSubfolders, sort_key: &str) -> PathBuf {
    match subfolders {
        ExportSubfolders::None => destination.to_path_buf(),
        ExportSubfolders::ByMonth => {
            let year = sort_key.get(0..4).filter(|y| y.chars().all(|c| c.is_ascii_digit()));
            let month = sort_key.get(5..7).filter(|m| m.chars().all(|c| c.is_ascii_digit()));
            match (year, month) {
                (Some(year), Some(month)) => destination.join(year).join(month),
                _ => destination.join("Undated"),
            }
        }
    }
}

pub(crate) fn file_stem(file_name: &str) -> &str {
    Path::new(file_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(file_name)
}

fn render(original: &Path, item: &ExportItem, options: &ExportOptions, dest: &Path) -> Result<(), String> {
    let exif = media::read_exif(original).unwrap_or_default();
    let decoded = media::decode_image(original, &exif, options.max_edge)?;
    let mut image = media::rotate_quarters(decoded.image, item.rotation);
    if let Some(max_edge) = options.max_edge {
        image = media::fit_within(&image, max_edge);
    }
    match options.format {
        ExportFormat::Jpeg => media::write_jpeg(&image, dest, options.quality.clamp(1, 100)),
        ExportFormat::Png => image
            .save_with_format(dest, image::ImageFormat::Png)
            .map_err(|e| format!("Encode {}: {e}", dest.display())),
    }
}

/// Exports one asset; returns the written path. Offloaded originals are
/// fetched from a storage location first.
fn export_item(
    conn: &Connection,
    root: &Path,
    item: &ExportItem,
    stem: &str,
    folder: &Path,
    options: &ExportOptions,
) -> Result<PathBuf, String> {
    let original = sync::local_original(conn, root, item.id)?;
    if !original.is_file() {
        return Err("original file is missing".into());
    }
    if options.kind == ExportKind::Current && item.media_type == "image" {
        let ext = match options.format {
            ExportFormat::Jpeg => "jpg",
            ExportFormat::Png => "png",
        };
        let dest = unique_path(folder, stem, ext);
        match render(&original, item, options, &dest) {
            Ok(()) => return Ok(dest),
            // Formats no decoder handles are exported as originals.
            Err(err) => eprintln!("[export] rendering {} failed, copying original: {err}", item.file_name),
        }
    }
    let ext = original.extension().and_then(|e| e.to_str()).unwrap_or("bin");
    let dest = unique_path(folder, stem, ext);
    fs::copy(&original, &dest).map_err(|e| format!("Copy to {}: {e}", dest.display()))?;
    Ok(dest)
}

pub fn export_assets(
    conn: &Connection,
    root: &Path,
    asset_ids: &[i64],
    options: &ExportOptions,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<TaskReport, String> {
    let destination = PathBuf::from(&options.destination);
    if !destination.is_dir() {
        return Err(format!("{} is not a folder", destination.display()));
    }
    let items = load_items(conn, asset_ids)?;
    let total = items.len() as u64;
    let digits = total.to_string().len().max(3);
    let mut report = TaskReport::default();
    for (index, item) in items.iter().enumerate() {
        let stem = match &options.naming {
            ExportNaming::Original => file_stem(&item.file_name).to_string(),
            ExportNaming::Title => item
                .title
                .clone()
                .unwrap_or_else(|| file_stem(&item.file_name).to_string()),
            ExportNaming::Sequential { prefix } => format!("{prefix}{:0digits$}", index + 1),
        };
        let folder = target_folder(&destination, options.subfolders, &item.sort_key);
        let result = fs::create_dir_all(&folder)
            .map_err(|e| format!("Create {}: {e}", folder.display()))
            .and_then(|_| export_item(conn, root, item, &sanitize(&stem), &folder, options));
        match result {
            Ok(_) => report.succeeded += 1,
            Err(err) => report.failed.push(format!("{}: {err}", item.file_name)),
        }
        on_progress(index as u64 + 1, total);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        db,
        import::{import_one, ImportContext, ImportOutcome},
        models::ImportCandidate,
        storage, thumbnails,
    };
    use image::GenericImageView;
    use tempfile::tempdir;

    fn import_png(conn: &mut Connection, root: &Path, dir: &Path, name: &str, width: u32, height: u32) -> i64 {
        let path = dir.join(name);
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(width, height, image::Rgb([width as u8, 0, 0])))
            .save(&path)
            .unwrap();
        let candidate = ImportCandidate {
            source_path: storage::path_string(&path),
            sha256: media::compute_sha256(&path).unwrap(),
            media_type: "image".into(),
            file_name: None,
        };
        match import_one(conn, root, &candidate, ImportContext::default()).unwrap() {
            ImportOutcome::Imported(id) => id,
            ImportOutcome::Duplicate(id) => id,
        }
    }

    #[test]
    fn exports_originals_and_rendered_versions() -> Result<(), String> {
        let temp = tempdir().map_err(|e| e.to_string())?;
        let root = temp.path().join("library");
        storage::ensure_layout(&root)?;
        let mut conn = db::create(&root)?;
        let a = import_png(&mut conn, &root, temp.path(), "a.png", 400, 200);
        let b = import_png(&mut conn, &root, temp.path(), "b.png", 300, 100);
        conn.execute("UPDATE assets SET title = 'Sun/set', captured_at = '2024-05-01T10:00:00+00:00' WHERE id = ?1", [a])
            .map_err(|e| e.to_string())?;
        conn.execute("UPDATE assets SET captured_at = '2024-06-01T10:00:00+00:00' WHERE id = ?1", [b])
            .map_err(|e| e.to_string())?;
        thumbnails::rotate(&mut conn, &root, &[a], 1)?;

        let out = temp.path().join("out");
        fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        let originals = ExportOptions {
            destination: storage::path_string(&out),
            kind: ExportKind::Original,
            format: ExportFormat::Jpeg,
            max_edge: None,
            quality: 90,
            naming: ExportNaming::Original,
            subfolders: ExportSubfolders::None,
        };
        let report = export_assets(&conn, &root, &[a, b], &originals, |_, _| {})?;
        assert_eq!(report.succeeded, 2);
        assert!(out.join("a.png").exists() && out.join("b.png").exists());
        // Exporting again does not overwrite.
        export_assets(&conn, &root, &[a], &originals, |_, _| {})?;
        assert!(out.join("a (1).png").exists());

        let rendered = ExportOptions {
            kind: ExportKind::Current,
            max_edge: Some(100),
            naming: ExportNaming::Title,
            subfolders: ExportSubfolders::ByMonth,
            ..originals.clone()
        };
        export_assets(&conn, &root, &[a, b], &rendered, |_, _| {})?;
        let sunset = out.join("2024").join("05").join("Sun_set.jpg");
        let image = image::open(&sunset).map_err(|e| e.to_string())?;
        assert_eq!(image.dimensions(), (50, 100), "rotated a quarter turn and fitted in 100px");
        assert!(out.join("2024").join("06").join("b.jpg").exists());

        let sequential = ExportOptions {
            naming: ExportNaming::Sequential { prefix: "Trip-".into() },
            ..originals
        };
        export_assets(&conn, &root, &[b, a], &sequential, |_, _| {})?;
        assert!(out.join("Trip-001.png").exists() && out.join("Trip-002.png").exists());
        Ok(())
    }

    #[test]
    fn sanitizes_file_names() {
        assert_eq!(sanitize("a/b:c?"), "a_b_c_");
        assert_eq!(sanitize(" ..."), "photo");
    }
}
