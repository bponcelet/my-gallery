//! Library-level operations: open, relocate and merge.

use chrono::Local;
use rusqlite::{Connection, OpenFlags};
use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::{
    assets::{self, CaptureInfo, NewAsset},
    db,
    media,
    models::{AssetQuery, AssetScope},
    storage,
};

/// Folder created inside a non-empty destination chosen for a library move.
const NESTED_LIBRARY_DIR: &str = "My Gallery Library";

/// Creates the library at `root` if needed, migrates it and returns its asset count.
pub fn open_or_create(root: &Path) -> Result<i64, String> {
    fs::create_dir_all(root).map_err(|e| format!("Create library: {e}"))?;
    storage::ensure_layout(root)?;
    let conn = db::create(root)?;
    db::ensure_library_row(&conn, root)?;
    assets::count(&conn, &AssetQuery::scope(AssetScope::Library))
}

fn is_empty_dir(path: &Path) -> Result<bool, String> {
    Ok(fs::read_dir(path)
        .map_err(|e| format!("Read {}: {e}", path.display()))?
        .next()
        .is_none())
}

fn nearest_existing_ancestor(path: &Path) -> Option<&Path> {
    path.ancestors().find(|p| p.exists())
}

/// Picks the folder the library will live in after a move to `requested`.
fn relocation_target(current: &Path, requested: &Path) -> Result<PathBuf, String> {
    if requested.join(db::DB_FILE).exists() {
        return Err(
            "This folder already contains a library. Use \"Merge Library\" to import its photos.".into(),
        );
    }
    let target = if requested.is_dir() && !is_empty_dir(requested)? {
        requested.join(NESTED_LIBRARY_DIR)
    } else {
        requested.to_path_buf()
    };
    if target.exists() && !(target.is_dir() && is_empty_dir(&target)?) {
        return Err(format!("{} already exists and is not empty.", target.display()));
    }

    let current = fs::canonicalize(current).map_err(|e| format!("Resolve library path: {e}"))?;
    if let Some(ancestor) = nearest_existing_ancestor(&target) {
        let ancestor = fs::canonicalize(ancestor).map_err(|e| format!("Resolve destination: {e}"))?;
        if ancestor.starts_with(&current) {
            return Err("The new location cannot be inside the current library.".into());
        }
    }
    Ok(target)
}

fn copy_dir_all(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("Create {}: {e}", dst.display()))?;
    for entry in fs::read_dir(src).map_err(|e| format!("Read {}: {e}", src.display()))? {
        let entry = entry.map_err(|e| format!("Read entry: {e}"))?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if entry.file_type().map_err(|e| format!("Entry type: {e}"))?.is_dir() {
            copy_dir_all(&from, &to)?;
        } else {
            fs::copy(&from, &to).map_err(|e| format!("Copy {}: {e}", from.display()))?;
        }
    }
    Ok(())
}

/// Moves the library folder to `requested` and returns the new root.
///
/// Paths in the database are library-relative, so only the folder moves.
/// A rename is attempted first; across volumes (external drive, NAS) the
/// library is copied and the original removed only after a complete copy.
pub fn relocate(current: &Path, requested: &Path) -> Result<PathBuf, String> {
    if current.exists() && fs::canonicalize(current).ok() == fs::canonicalize(requested).ok() {
        return Ok(current.to_path_buf());
    }
    let target = relocation_target(current, requested)?;
    {
        // Fold the WAL into the main file so the database is self-contained.
        let conn = db::open(current)?;
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .map_err(|e| format!("Checkpoint DB: {e}"))?;
    }
    if target.exists() {
        fs::remove_dir(&target).map_err(|e| format!("Prepare destination: {e}"))?;
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Create destination: {e}"))?;
    }
    if fs::rename(current, &target).is_err() {
        if let Err(err) = copy_dir_all(current, &target) {
            let _ = fs::remove_dir_all(&target);
            return Err(format!("Library move failed, nothing was changed: {err}"));
        }
        if let Err(err) = fs::remove_dir_all(current) {
            eprintln!("[library] moved, but could not remove {}: {err}", current.display());
        }
    }

    let conn = db::open(&target)?;
    conn.execute("UPDATE libraries SET path = ?1", [storage::path_string(&target)])
        .map_err(|e| format!("Update library path: {e}"))?;
    Ok(target)
}

fn copy_into_library(source: &Path, destination: &Path) -> Result<(), String> {
    if destination.exists() {
        return Ok(());
    }
    let temp = destination.with_extension("tmp");
    fs::copy(source, &temp).map_err(|e| format!("Copy {}: {e}", source.display()))?;
    fs::rename(&temp, destination).map_err(|e| format!("Move {}: {e}", destination.display()))
}

/// Copies every non-deleted asset of the library at `source_root` that is not
/// already in `target_root`. The source library is opened read-only and may use
/// any schema version. Returns the number of merged assets.
pub fn merge(target_root: &Path, source_root: &Path) -> Result<u64, String> {
    let source_db = source_root.join(db::DB_FILE);
    if !source_db.is_file() {
        return Err("No library found in the selected folder.".into());
    }
    let source = Connection::open_with_flags(&source_db, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("Open source library: {e}"))?;
    let asset_columns = db::table_columns(&source, "assets")?;
    let relative = asset_columns.contains("original_key");
    let (original_col, variant_col) = if relative {
        ("original_key", "rel_path")
    } else {
        ("original_path", "path")
    };
    let optional = |column: &str| {
        if asset_columns.contains(column) {
            column.to_string()
        } else {
            "NULL".to_string()
        }
    };
    let select = format!(
        "SELECT id, sha256, media_type, {original_col}, file_name, width, height, duration, file_size,
                captured_at, {}, {}, {}, {}, {}, {}, {}, imported_at
         FROM assets WHERE {} IS NULL",
        optional("camera_make"),
        optional("camera_model"),
        optional("lens_model"),
        optional("f_number"),
        optional("exposure_time"),
        optional("iso"),
        optional("focal_length"),
        optional("deleted_at"),
    );

    let mut target = db::open(target_root)?;
    let mut stmt = source.prepare(&select).map_err(|e| format!("Read source assets: {e}"))?;
    let mut rows = stmt.query([]).map_err(|e| format!("Read source assets: {e}"))?;
    let mut variant_stmt = source
        .prepare(&format!("SELECT variant_type, {variant_col} FROM asset_variants WHERE asset_id = ?1"))
        .map_err(|e| format!("Read source variants: {e}"))?;

    let mut merged = 0u64;
    while let Some(row) = rows.next().map_err(|e| format!("Read source row: {e}"))? {
        let read = |e: rusqlite::Error| format!("Read source row: {e}");
        let source_id: i64 = row.get(0).map_err(read)?;
        let Some(sha256) = row.get::<_, Option<String>>(1).map_err(read)? else {
            continue;
        };
        if assets::find_by_sha(&target, &sha256)?.is_some() {
            continue;
        }
        let stored_original: String = row.get(3).map_err(read)?;
        let source_original = storage::resolve(source_root, &stored_original);
        let ext = source_original.extension().and_then(|e| e.to_str()).unwrap_or("bin");
        let original_key = storage::original_key(&sha256, ext)?;
        if let Err(err) = copy_into_library(
            &source_original,
            &storage::resolve_for_write(target_root, &original_key)?,
        ) {
            eprintln!("[merge] skipping {sha256}: {err}");
            continue;
        }

        let mut small = None;
        let mut medium = None;
        let variants = variant_stmt
            .query_map([source_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| format!("Read source variants: {e}"))?;
        for variant in variants {
            let (variant_type, stored) = variant.map_err(|e| format!("Read variant: {e}"))?;
            let (slot, key) = match variant_type.as_str() {
                "small_thumb" => (&mut small, storage::small_thumb_key(&sha256)?),
                "medium_thumb" => (&mut medium, storage::medium_thumb_key(&sha256)?),
                _ => continue,
            };
            let destination = storage::resolve_for_write(target_root, &key)?;
            if copy_into_library(&storage::resolve(source_root, &stored), &destination).is_ok() {
                *slot = Some(key);
            }
        }

        let format = media::extension_lowercase(&source_original);
        assets::insert(
            &mut target,
            &NewAsset {
                sha256,
                format,
                import_id: None,
                preview_key: None,
                media_type: row
                    .get::<_, Option<String>>(2)
                    .map_err(read)?
                    .unwrap_or_else(|| "image".into()),
                original_key,
                file_name: row.get(4).map_err(read)?,
                width: row.get(5).map_err(read)?,
                height: row.get(6).map_err(read)?,
                duration: row.get(7).map_err(read)?,
                file_size: row.get::<_, Option<i64>>(8).map_err(read)?.unwrap_or(0),
                capture: CaptureInfo {
                    captured_at: row.get(9).map_err(read)?,
                    camera_make: row.get(10).map_err(read)?,
                    camera_model: row.get(11).map_err(read)?,
                    lens_model: row.get(12).map_err(read)?,
                    f_number: row.get(13).map_err(read)?,
                    exposure_time: row.get(14).map_err(read)?,
                    iso: row.get(15).map_err(read)?,
                    focal_length: row.get(16).map_err(read)?,
                },
                imported_at: row
                    .get::<_, Option<String>>(17)
                    .map_err(read)?
                    .unwrap_or_else(|| Local::now().to_rfc3339()),
                thumb_keys: small.zip(medium),
                // Read from the copied original by the places backfill.
                location: None,
                location_scanned: false,
            },
        )?;
        merged += 1;
    }
    Ok(merged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{import, models::ImportCandidate};
    use tempfile::tempdir;

    fn library_with_photo(root: &Path, source_dir: &Path, seed: u8) -> Result<(), String> {
        open_or_create(root)?;
        fs::create_dir_all(source_dir).map_err(|e| e.to_string())?;
        let photo = source_dir.join(format!("photo{seed}.png"));
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(8, 8, image::Rgb([seed, 0, 0])))
            .save(&photo)
            .map_err(|e| e.to_string())?;
        let mut conn = db::open(root)?;
        import::import_one(
            &mut conn,
            root,
            &ImportCandidate {
                source_path: storage::path_string(&photo),
                sha256: media::compute_sha256(&photo)?,
                media_type: "image".into(),
                file_name: None,
            },
            import::ImportContext::default(),
        )?;
        Ok(())
    }

    #[test]
    fn relocates_into_nested_folder_and_keeps_assets_readable() -> Result<(), String> {
        let temp = tempdir().map_err(|e| e.to_string())?;
        let current = temp.path().join("lib");
        library_with_photo(&current, &temp.path().join("src"), 1)?;
        let destination = temp.path().join("dest");
        fs::create_dir_all(&destination).map_err(|e| e.to_string())?;
        fs::write(destination.join("other.txt"), "x").map_err(|e| e.to_string())?;

        assert!(relocate(&current, &current.join("inner")).is_err());
        let moved = relocate(&current, &destination)?;
        assert_eq!(moved, destination.join(NESTED_LIBRARY_DIR));
        assert!(!current.exists());

        let conn = db::open(&moved)?;
        let tile = &assets::list_tiles(&conn, &moved, &AssetQuery::scope(AssetScope::Library), 0, 1)?[0];
        let asset = assets::get(&conn, &moved, tile.id)?.unwrap();
        assert!(Path::new(&asset.original_path).exists());
        assert!(relocate(&moved, &moved).is_ok());
        Ok(())
    }

    #[test]
    fn merges_new_assets_only() -> Result<(), String> {
        let temp = tempdir().map_err(|e| e.to_string())?;
        let src = temp.path().join("src");
        let target = temp.path().join("target");
        let other = temp.path().join("other");
        library_with_photo(&target, &src, 1)?;
        library_with_photo(&other, &src, 1)?;
        library_with_photo(&other, &src, 2)?;

        assert_eq!(merge(&target, &other)?, 1);
        let conn = db::open(&target)?;
        assert_eq!(assets::count(&conn, &AssetQuery::scope(AssetScope::Library))?, 2);
        assert_eq!(merge(&target, &other)?, 0);
        assert!(merge(&target, temp.path()).is_err());
        Ok(())
    }
}
