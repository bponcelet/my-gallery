//! Derived images: thumbnails (rotation applied) and display previews.
//!
//! Thumbnails come from the Rust decoders at import time, from the webview for
//! media Rust cannot decode (video poster frames), or from a full rebuild.
//! Every regeneration bumps `assets.thumb_version` so the UI reloads them.

use chrono::Local;
use rusqlite::{Connection, OptionalExtension};
use std::path::Path;

use crate::{
    assets,
    media::{self, ExifMetadata},
    models::{TaskReport, ThumbnailRequest},
    storage,
};

/// Decode target for formats that only need thumbnails.
const THUMB_DECODE_EDGE: u32 = 1024;

pub struct Derivatives {
    pub thumb_keys: (String, String),
    pub preview_key: Option<String>,
    pub width: u32,
    pub height: u32,
}

/// Decodes `original` and writes its thumbnails (with `rotation` clockwise
/// quarter turns) and, for formats the webview cannot display, a preview.
pub fn generate(
    root: &Path,
    sha256: &str,
    original: &Path,
    exif: &ExifMetadata,
    rotation: i64,
) -> Result<Derivatives, String> {
    let needs_preview = media::needs_preview(original);
    let decode_edge = if needs_preview { media::PREVIEW_EDGE } else { THUMB_DECODE_EDGE };
    let decoded = media::decode_image(original, exif, Some(decode_edge))?;
    let preview_key = if needs_preview {
        let key = storage::preview_key(sha256)?;
        media::write_preview(&decoded.image, &storage::resolve_for_write(root, &key)?)?;
        Some(key)
    } else {
        None
    };
    let thumb_keys = write_rotated_thumbnails(root, sha256, decoded.image, rotation)?;
    Ok(Derivatives {
        thumb_keys,
        preview_key,
        width: decoded.width,
        height: decoded.height,
    })
}

/// Writes a display preview of any decodable image and returns its key.
pub fn write_preview_for(sha256: &str, original: &Path, root: &Path) -> Result<String, String> {
    let exif = media::read_exif(original).unwrap_or_default();
    let decoded = media::decode_image(original, &exif, Some(media::PREVIEW_EDGE))?;
    let key = storage::preview_key(sha256)?;
    media::write_preview(&decoded.image, &storage::resolve_for_write(root, &key)?)?;
    Ok(key)
}

fn write_rotated_thumbnails(
    root: &Path,
    sha256: &str,
    image: image::DynamicImage,
    rotation: i64,
) -> Result<(String, String), String> {
    let small_key = storage::small_thumb_key(sha256)?;
    let medium_key = storage::medium_thumb_key(sha256)?;
    media::write_thumbnails(
        &media::rotate_quarters(image, rotation),
        &storage::resolve_for_write(root, &small_key)?,
        &storage::resolve_for_write(root, &medium_key)?,
    )?;
    Ok((small_key, medium_key))
}

fn record_thumbnails(conn: &Connection, asset_id: i64, keys: &(String, String)) -> Result<(), String> {
    assets::set_variant(conn, asset_id, "small_thumb", &keys.0)?;
    assets::set_variant(conn, asset_id, "medium_thumb", &keys.1)?;
    conn.execute(
        "UPDATE assets SET thumb_version = thumb_version + 1, thumb_failed_at = NULL WHERE id = ?1",
        [asset_id],
    )
    .map_err(|e| format!("Update thumbnail version: {e}"))?;
    Ok(())
}

/// Rotates assets by `quarters` clockwise quarter turns. The original is never
/// modified: the rotation is stored and applied to the existing thumbnails.
pub fn rotate(conn: &mut Connection, root: &Path, asset_ids: &[i64], quarters: i64) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| format!("Begin rotate: {e}"))?;
    for asset_id in asset_ids {
        rotate_in(&tx, root, *asset_id, quarters)?;
    }
    tx.commit().map_err(|e| format!("Commit rotate: {e}"))
}

/// Rotates one asset inside the caller's transaction.
pub fn rotate_in(tx: &Connection, root: &Path, asset_id: i64, quarters: i64) -> Result<(), String> {
    tx.execute(
        "UPDATE assets SET rotation = ((rotation + ?1) % 4 + 4) % 4, thumb_version = thumb_version + 1 WHERE id = ?2",
        (quarters, asset_id),
    )
    .map_err(|e| format!("Update rotation: {e}"))?;
    let mut stmt = tx
        .prepare_cached(
            "SELECT rel_path FROM asset_variants WHERE asset_id = ?1 AND variant_type IN ('small_thumb', 'medium_thumb')",
        )
        .map_err(|e| format!("Prepare thumbnails: {e}"))?;
    let keys: Vec<String> = stmt
        .query_map([asset_id], |row| row.get(0))
        .map_err(|e| format!("Query thumbnails: {e}"))?
        .collect::<Result<_, _>>()
        .map_err(|e| format!("Read thumbnail: {e}"))?;
    for key in keys {
        let path = storage::resolve(root, &key);
        let image = image::open(&path).map_err(|e| format!("Open {}: {e}", path.display()))?;
        media::write_jpeg(&media::rotate_quarters(image, quarters), &path, 90)?;
    }
    Ok(())
}

/// Assets without thumbnails that the webview should try to render
/// (videos, or images no Rust/OS decoder handled), newest first.
pub fn pending_requests(conn: &Connection, root: &Path, limit: i64) -> Result<Vec<ThumbnailRequest>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT a.id, COALESCE(a.media_type, 'image'), a.original_key FROM assets a
             WHERE a.deleted_at IS NULL AND a.thumb_failed_at IS NULL
               AND NOT EXISTS (SELECT 1 FROM asset_variants v WHERE v.asset_id = a.id AND v.variant_type = 'medium_thumb')
             ORDER BY a.id DESC LIMIT ?1",
        )
        .map_err(|e| format!("Prepare thumbnail requests: {e}"))?;
    let rows = stmt
        .query_map([limit], |row| {
            let key: String = row.get(2)?;
            Ok(ThumbnailRequest {
                id: row.get(0)?,
                media_type: row.get(1)?,
                original_path: storage::path_string(&storage::resolve(root, &key)),
            })
        })
        .map_err(|e| format!("Query thumbnail requests: {e}"))?;
    rows.collect::<Result<_, _>>()
        .map_err(|e| format!("Read thumbnail request: {e}"))
}

/// Stores a thumbnail rendered by the webview (e.g. a video poster frame) and
/// fills in dimensions and duration when they are still unknown.
pub fn save_generated(
    conn: &mut Connection,
    root: &Path,
    asset_id: i64,
    bytes: &[u8],
    width: Option<i64>,
    height: Option<i64>,
    duration: Option<f64>,
) -> Result<(), String> {
    let (sha256, rotation): (String, i64) = conn
        .query_row("SELECT sha256, rotation FROM assets WHERE id = ?1", [asset_id], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()
        .map_err(|e| format!("Read asset: {e}"))?
        .ok_or_else(|| format!("Asset {asset_id} not found"))?;
    let decoded = media::decode_bytes(bytes)?;
    let keys = write_rotated_thumbnails(root, &sha256, decoded.image, rotation)?;
    let tx = conn.transaction().map_err(|e| format!("Begin thumbnail save: {e}"))?;
    record_thumbnails(&tx, asset_id, &keys)?;
    tx.execute(
        "UPDATE assets SET width = COALESCE(width, ?1), height = COALESCE(height, ?2),
                duration = COALESCE(duration, ?3) WHERE id = ?4",
        (width, height, duration, asset_id),
    )
    .map_err(|e| format!("Update dimensions: {e}"))?;
    tx.commit().map_err(|e| format!("Commit thumbnail save: {e}"))
}

/// Records that no thumbnail could be produced, so it is not retried until
/// the next rebuild.
pub fn mark_failed(conn: &Connection, asset_id: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE assets SET thumb_failed_at = ?1 WHERE id = ?2",
        (Local::now().to_rfc3339(), asset_id),
    )
    .map_err(|e| format!("Mark thumbnail failure: {e}"))?;
    Ok(())
}

/// Regenerates thumbnails and previews of every image from its original and
/// lets the webview retry the others (videos).
pub fn rebuild_all(
    conn: &mut Connection,
    root: &Path,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<TaskReport, String> {
    conn.execute("UPDATE assets SET thumb_failed_at = NULL", [])
        .map_err(|e| format!("Reset thumbnail failures: {e}"))?;
    let rows: Vec<(i64, String, String, i64, String)> = {
        let mut stmt = conn
            .prepare(
                "SELECT id, sha256, original_key, rotation, file_name FROM assets
                 WHERE COALESCE(media_type, 'image') = 'image' AND sha256 IS NOT NULL AND offloaded = 0",
            )
            .map_err(|e| format!("List images: {e}"))?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)))
            .map_err(|e| format!("List images: {e}"))?;
        rows.collect::<Result<_, _>>()
            .map_err(|e| format!("List images: {e}"))?
    };
    let total = rows.len() as u64;
    let mut report = TaskReport::default();
    for (done, (asset_id, sha256, key, rotation, file_name)) in rows.into_iter().enumerate() {
        let original = storage::resolve(root, &key);
        let exif = media::read_exif(&original).unwrap_or_default();
        match generate(root, &sha256, &original, &exif, rotation) {
            Ok(derivatives) => {
                let tx = conn.transaction().map_err(|e| format!("Begin rebuild: {e}"))?;
                record_thumbnails(&tx, asset_id, &derivatives.thumb_keys)?;
                if let Some(preview) = &derivatives.preview_key {
                    assets::set_variant(&tx, asset_id, "preview", preview)?;
                }
                tx.execute(
                    "UPDATE assets SET width = ?1, height = ?2 WHERE id = ?3",
                    (i64::from(derivatives.width), i64::from(derivatives.height), asset_id),
                )
                .map_err(|e| format!("Update dimensions: {e}"))?;
                tx.commit().map_err(|e| format!("Commit rebuild: {e}"))?;
                report.succeeded += 1;
            }
            Err(err) => report.failed.push(format!("{file_name}: {err}")),
        }
        on_progress(done as u64 + 1, total);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{assets::tests::seed, db, models::{AssetQuery, AssetScope}};
    use image::GenericImageView;
    use tempfile::tempdir;

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(image::RgbImage::new(width, height))
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn webview_thumbnails_rotation_and_requests() -> Result<(), String> {
        let temp = tempdir().map_err(|e| e.to_string())?;
        let root = temp.path();
        storage::ensure_layout(root)?;
        let mut conn = db::create(root)?;
        let video = seed(&mut conn, "aaaa", "2024-01-01T00:00:00+00:00", "video");

        let pending = pending_requests(&conn, root, 10)?;
        assert_eq!(pending.iter().map(|r| r.id).collect::<Vec<_>>(), vec![video]);

        save_generated(&mut conn, root, video, &png_bytes(320, 180), Some(1920), Some(1080), Some(12.5))?;
        assert!(pending_requests(&conn, root, 10)?.is_empty());
        let asset = assets::get(&conn, root, video)?.unwrap();
        assert_eq!((asset.width, asset.height, asset.duration), (Some(1920), Some(1080), Some(12.5)));
        assert_eq!(asset.thumb_version, 1);

        rotate(&mut conn, root, &[video], -1)?;
        let asset = assets::get(&conn, root, video)?.unwrap();
        assert_eq!(asset.rotation, 3);
        let thumb = image::open(asset.thumb_path.unwrap()).map_err(|e| e.to_string())?;
        assert_eq!(thumb.dimensions(), (180, 320));

        let other = seed(&mut conn, "bbbb", "2024-01-02T00:00:00+00:00", "video");
        mark_failed(&conn, other)?;
        assert!(pending_requests(&conn, root, 10)?.is_empty());
        let tiles = assets::list_tiles(&conn, root, &AssetQuery::scope(AssetScope::Library), 0, 10)?;
        assert_eq!(tiles.len(), 2);
        Ok(())
    }
}
