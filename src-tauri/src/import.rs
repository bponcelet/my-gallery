//! Import pipeline: scanning sources, importing files and clipboard images.

use chrono::{DateTime, Local};
use rusqlite::Connection;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    sync::{atomic::AtomicU64, Mutex},
    time::SystemTime,
};
use walkdir::WalkDir;

use crate::{
    albums,
    assets::{self, CaptureInfo, NewAsset},
    db,
    media::{self, ExifMetadata},
    models::{ImportCandidate, ImportOptions, ImportScanResult, ImportSummary, ScannedAsset},
    storage, thumbnails,
};

/// How often (in files) the scan reports progress.
const SCAN_PROGRESS_INTERVAL: u64 = 25;

#[derive(Clone)]
pub struct ImportJobState {
    pub status: String,
    pub files_scanned: u64,
    pub files_imported: u64,
    pub duplicates_skipped: u64,
    pub errors: Vec<String>,
}

#[derive(Default)]
pub struct ImportState {
    pub jobs: Mutex<HashMap<u64, ImportJobState>>,
    pub counter: AtomicU64,
}

fn display_date(modified: SystemTime) -> String {
    DateTime::<Local>::from(modified).format("%b %d, %Y").to_string()
}

/// Hashes every supported file under `sources` and splits them into new and
/// already-imported assets. `on_progress` receives the running file count.
pub fn scan_sources(
    conn: &Connection,
    sources: &[String],
    mut on_progress: impl FnMut(u64),
) -> Result<ImportScanResult, String> {
    let mut result = ImportScanResult::default();
    let mut seen = HashSet::new();

    for source in sources {
        let files = WalkDir::new(source)
            .follow_links(false)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_file() && media::is_supported(entry.path()));
        for entry in files {
            let path = entry.path();
            let source_path = storage::path_string(path);
            if !seen.insert(source_path.clone()) {
                continue;
            }
            // An unreadable file (locked, permission denied) must not abort the whole scan.
            let (metadata, sha256) = match fs::metadata(path)
                .map_err(|e| format!("Metadata {source_path}: {e}"))
                .and_then(|m| Ok((m, media::compute_sha256(path)?)))
            {
                Ok(read) => read,
                Err(err) => {
                    eprintln!("[scan] skipping {err}");
                    continue;
                }
            };
            let scanned = ScannedAsset {
                file_name: path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Unknown")
                    .to_string(),
                media_type: media::media_type_from_path(path).to_string(),
                size_bytes: metadata.len(),
                modified: metadata.modified().ok().map(display_date),
                preview_path: source_path.clone(),
                source_path,
                sha256,
            };

            result.totals.files_scanned += 1;
            if assets::find_by_sha(conn, &scanned.sha256)?.is_some() {
                result.totals.already_imported += 1;
                result.already_imported.push(scanned);
            } else {
                result.totals.new_assets += 1;
                result.new_assets.push(scanned);
            }
            if result.totals.files_scanned % SCAN_PROGRESS_INTERVAL == 0 {
                on_progress(result.totals.files_scanned);
            }
        }
    }
    on_progress(result.totals.files_scanned);
    Ok(result)
}

fn copy_atomic(source: &Path, destination: &Path) -> Result<(), String> {
    if destination.exists() {
        return Ok(());
    }
    let temp_path = destination.with_extension("tmp");
    fs::copy(source, &temp_path).map_err(|e| format!("Copy {}: {e}", source.display()))?;
    fs::rename(&temp_path, destination).map_err(|e| format!("Move {}: {e}", destination.display()))
}

fn capture_info(exif: ExifMetadata, fallback_date: Option<String>) -> CaptureInfo {
    CaptureInfo {
        captured_at: exif.captured_at().or(fallback_date),
        camera_make: exif.camera_make,
        camera_model: exif.camera_model,
        lens_model: exif.lens_model,
        f_number: exif.f_number,
        exposure_time: exif.exposure_time,
        iso: exif.iso.map(i64::from),
        focal_length: exif.focal_length,
    }
}

/// How files enter the library.
#[derive(Clone, Copy)]
pub struct ImportContext {
    /// Copy originals into the library; otherwise reference them in place.
    pub copy_files: bool,
    pub import_id: Option<i64>,
}

impl Default for ImportContext {
    fn default() -> Self {
        Self { copy_files: true, import_id: None }
    }
}

#[derive(Debug, PartialEq)]
pub enum ImportOutcome {
    Imported(i64),
    /// Same content already in the library (existing asset id).
    Duplicate(i64),
}

/// Imports one file: stores or references the original, extracts metadata
/// and generates thumbnails. Thumbnail failures are not fatal (the webview
/// may render one later, e.g. video poster frames).
pub fn import_one(
    conn: &mut Connection,
    root: &Path,
    candidate: &ImportCandidate,
    context: ImportContext,
) -> Result<ImportOutcome, String> {
    if let Some(existing) = assets::find_by_sha(conn, &candidate.sha256)? {
        return Ok(ImportOutcome::Duplicate(existing));
    }
    let source = Path::new(&candidate.source_path);
    let metadata = fs::metadata(source).map_err(|e| format!("Metadata {}: {e}", source.display()))?;
    let ext = source.extension().and_then(|e| e.to_str()).unwrap_or("bin");
    let (original_key, original_path) = if context.copy_files {
        let key = storage::original_key(&candidate.sha256, ext)?;
        let path = storage::resolve_for_write(root, &key)?;
        copy_atomic(source, &path)?;
        (key, path)
    } else {
        let absolute = fs::canonicalize(source).unwrap_or_else(|_| source.to_path_buf());
        (storage::path_string(&absolute), absolute)
    };

    let is_image = candidate.media_type == "image";
    let mut fallback_date = metadata.modified().ok().map(|t| DateTime::<Local>::from(t).to_rfc3339());
    let mut duration = None;
    let mut location = None;
    let exif = if is_image {
        let exif = media::read_exif(&original_path).unwrap_or_default();
        location = exif.latitude.zip(exif.longitude);
        exif
    } else {
        if let Some(video) = media::read_video_info(&original_path) {
            fallback_date = video.created_at.or(fallback_date);
            duration = video.duration;
            location = video.location;
        }
        ExifMetadata::default()
    };
    let derivatives = if is_image {
        thumbnails::generate(root, &candidate.sha256, &original_path, &exif, 0)
            .map_err(|err| eprintln!("[import] no thumbnail for {}: {err}", candidate.source_path))
            .ok()
    } else {
        None
    };

    let asset_id = assets::insert(
        conn,
        &NewAsset {
            sha256: candidate.sha256.clone(),
            media_type: candidate.media_type.clone(),
            format: media::extension_lowercase(source),
            original_key,
            file_name: candidate.file_name.clone().unwrap_or_else(|| {
                source
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Unknown")
                    .to_string()
            }),
            width: derivatives.as_ref().map(|d| i64::from(d.width)),
            height: derivatives.as_ref().map(|d| i64::from(d.height)),
            duration,
            file_size: metadata.len() as i64,
            capture: capture_info(exif, fallback_date),
            imported_at: Local::now().to_rfc3339(),
            import_id: context.import_id,
            preview_key: derivatives.as_ref().and_then(|d| d.preview_key.clone()),
            thumb_keys: derivatives.map(|d| d.thumb_keys),
            location,
            location_scanned: true,
        },
    )?;
    Ok(ImportOutcome::Imported(asset_id))
}

/// Imports image bytes pasted from the clipboard. Returns the asset id
/// (the existing one if the same image is already in the library).
pub fn import_image_bytes(conn: &mut Connection, root: &Path, bytes: &[u8]) -> Result<i64, String> {
    if bytes.is_empty() {
        return Err("Clipboard is empty".into());
    }
    let sha256 = media::sha256_bytes(bytes);
    if let Some(id) = assets::find_by_sha(conn, &sha256)? {
        return Ok(id);
    }
    let ext = media::image_extension(bytes);
    let original_key = storage::original_key(&sha256, ext)?;
    let original_path = storage::resolve_for_write(root, &original_key)?;
    fs::write(&original_path, bytes).map_err(|e| format!("Write clipboard image: {e}"))?;
    let derivatives = thumbnails::generate(root, &sha256, &original_path, &ExifMetadata::default(), 0)?;
    assets::insert(
        conn,
        &NewAsset {
            sha256,
            media_type: "image".into(),
            format: Some(ext.into()),
            original_key,
            file_name: "Clipboard Image".into(),
            width: Some(i64::from(derivatives.width)),
            height: Some(i64::from(derivatives.height)),
            duration: None,
            file_size: bytes.len() as i64,
            capture: CaptureInfo::default(),
            imported_at: Local::now().to_rfc3339(),
            import_id: None,
            preview_key: derivatives.preview_key,
            thumb_keys: Some(derivatives.thumb_keys),
            location: None,
            location_scanned: true,
        },
    )
}

/// Album for an asset under "albums from folders": the source's parent folder name.
fn folder_album(conn: &Connection, source: &Path, cache: &mut HashMap<String, i64>) -> Result<Option<i64>, String> {
    let Some(name) = source.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()) else {
        return Ok(None);
    };
    if let Some(id) = cache.get(name) {
        return Ok(Some(*id));
    }
    let id = albums::find_or_create(conn, name)?;
    cache.insert(name.to_string(), id);
    Ok(Some(id))
}

/// Runs an import job, updating `state` after every file and calling
/// `on_progress` with the job snapshot.
pub fn run_job(
    state: &ImportState,
    import_id: u64,
    root: &Path,
    candidates: Vec<ImportCandidate>,
    options: &ImportOptions,
    copy_files: bool,
    mut on_progress: impl FnMut(&ImportJobState),
) -> Result<(), String> {
    let mut conn = db::open(root)?;
    conn.execute(
        "INSERT INTO imports (library_id, started_at, status, files_scanned, files_imported, duplicates_skipped)
         VALUES (1, ?1, 'running', ?2, 0, 0)",
        (Local::now().to_rfc3339(), candidates.len() as i64),
    )
    .map_err(|e| format!("Insert import row: {e}"))?;
    let context = ImportContext {
        copy_files,
        import_id: Some(conn.last_insert_rowid()),
    };
    let mut folder_albums = HashMap::new();

    let update_job = |apply: &dyn Fn(&mut ImportJobState)| -> Option<ImportJobState> {
        let mut jobs = state.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.get_mut(&import_id).map(|job| {
            apply(job);
            job.clone()
        })
    };

    for candidate in candidates {
        let outcome = import_one(&mut conn, root, &candidate, context).and_then(|outcome| {
            let asset_id = match outcome {
                ImportOutcome::Imported(id) | ImportOutcome::Duplicate(id) => id,
            };
            let mut target_albums: Vec<i64> = options.album_id.into_iter().collect();
            if options.albums_from_folders {
                target_albums.extend(folder_album(&conn, Path::new(&candidate.source_path), &mut folder_albums)?);
            }
            for album_id in target_albums {
                albums::add_assets(&mut conn, album_id, &[asset_id])?;
            }
            Ok(outcome)
        });
        let snapshot = update_job(&|job| match &outcome {
            Ok(ImportOutcome::Imported(_)) => job.files_imported += 1,
            Ok(ImportOutcome::Duplicate(_)) => job.duplicates_skipped += 1,
            Err(err) => job.errors.push(format!("{}: {err}", candidate.source_path)),
        });
        if let Some(snapshot) = snapshot {
            on_progress(&snapshot);
        }
    }

    let final_state = update_job(&|job| job.status = "success".into())
        .ok_or_else(|| "Import job missing".to_string())?;
    conn.execute(
        "UPDATE imports SET completed_at = ?1, files_imported = ?2, duplicates_skipped = ?3, status = ?4 WHERE id = ?5",
        (
            Local::now().to_rfc3339(),
            final_state.files_imported as i64,
            final_state.duplicates_skipped as i64,
            &final_state.status,
            context.import_id,
        ),
    )
    .map_err(|e| format!("Update import row: {e}"))?;
    Ok(())
}

/// Past import sessions that still have visible assets, newest first.
pub fn list_imports(conn: &Connection, root: &Path) -> Result<Vec<ImportSummary>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT i.id, i.started_at, COUNT(a.id),
                    (SELECT v.rel_path FROM assets c
                       JOIN asset_variants v ON v.asset_id = c.id AND v.variant_type = 'medium_thumb'
                      WHERE c.import_id = i.id AND c.deleted_at IS NULL AND c.hidden = 0
                      ORDER BY c.id LIMIT 1)
             FROM imports i
             JOIN assets a ON a.import_id = i.id AND a.deleted_at IS NULL AND a.hidden = 0
             GROUP BY i.id
             ORDER BY i.started_at DESC, i.id DESC",
        )
        .map_err(|e| format!("Prepare imports: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            let cover: Option<String> = row.get(3)?;
            Ok(ImportSummary {
                id: row.get(0)?,
                started_at: row.get(1)?,
                asset_count: row.get(2)?,
                cover_path: cover.map(|key| storage::path_string(&storage::resolve(root, &key))),
            })
        })
        .map_err(|e| format!("Query imports: {e}"))?;
    rows.collect::<Result<_, _>>()
        .map_err(|e| format!("Read import row: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{AssetQuery, AssetScope};
    use tempfile::tempdir;

    fn create_test_image(path: &Path) -> Result<(), String> {
        let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(16, 16, |x, y| {
            image::Rgb([(x * 10) as u8, (y * 10) as u8, 100])
        }));
        image.save(path).map_err(|e| format!("Save test image: {e}"))
    }

    fn new_library(root: &Path) -> Result<Connection, String> {
        storage::ensure_layout(root)?;
        db::create(root)
    }

    fn candidate(path: &Path, media_type: &str) -> Result<ImportCandidate, String> {
        Ok(ImportCandidate {
            source_path: storage::path_string(path),
            sha256: media::compute_sha256(path)?,
            media_type: media_type.into(),
            file_name: None,
        })
    }

    fn library() -> AssetQuery {
        AssetQuery::scope(AssetScope::Library)
    }

    #[test]
    fn scan_classifies_already_imported_vs_new() -> Result<(), String> {
        let temp = tempdir().map_err(|e| e.to_string())?;
        let library_root = temp.path().join("library");
        let mut conn = new_library(&library_root)?;
        let source_dir = temp.path().join("source");
        fs::create_dir_all(&source_dir).map_err(|e| e.to_string())?;
        let imported_path = source_dir.join("imported.jpg");
        let new_path = source_dir.join("new.png");
        create_test_image(&imported_path)?;
        create_test_image(&new_path)?;
        fs::write(source_dir.join("notes.txt"), "ignored").map_err(|e| e.to_string())?;
        import_one(&mut conn, &library_root, &candidate(&imported_path, "image")?, ImportContext::default())?;

        let mut reported = 0;
        let result = scan_sources(&conn, &[storage::path_string(&source_dir)], |n| reported = n)?;
        assert_eq!(result.already_imported.len(), 1);
        assert_eq!(result.new_assets.len(), 1);
        assert_eq!(result.totals.files_scanned, 2);
        assert_eq!(reported, 2);
        Ok(())
    }

    #[test]
    fn import_stores_relative_keys_and_thumbnails() -> Result<(), String> {
        let temp = tempdir().map_err(|e| e.to_string())?;
        let library_root = temp.path().join("library");
        let mut conn = new_library(&library_root)?;
        let source = temp.path().join("photo.jpg");
        create_test_image(&source)?;
        let candidate = candidate(&source, "image")?;

        let ImportOutcome::Imported(id) = import_one(&mut conn, &library_root, &candidate, ImportContext::default())? else {
            panic!("expected a new asset");
        };
        assert_eq!(
            import_one(&mut conn, &library_root, &candidate, ImportContext::default())?,
            ImportOutcome::Duplicate(id)
        );

        let key: String = conn
            .query_row("SELECT original_key FROM assets", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        assert_eq!(key, storage::original_key(&candidate.sha256, "jpg")?);
        assert!(storage::resolve(&library_root, &key).exists());
        let tile = &assets::list_tiles(&conn, &library_root, &library(), 0, 1)?[0];
        assert!(Path::new(tile.thumb_path.as_ref().unwrap()).exists());
        let asset = assets::get(&conn, &library_root, tile.id)?.unwrap();
        assert_eq!((asset.width, asset.height), (Some(16), Some(16)));
        assert_eq!(asset.format.as_deref(), Some("jpg"));
        assert_eq!(asset.display_path, asset.original_path);
        assert!(!asset.is_referenced);
        Ok(())
    }

    #[test]
    fn reference_mode_keeps_originals_in_place() -> Result<(), String> {
        let temp = tempdir().map_err(|e| e.to_string())?;
        let library_root = temp.path().join("library");
        let mut conn = new_library(&library_root)?;
        let source = temp.path().join("photo.png");
        create_test_image(&source)?;
        let context = ImportContext { copy_files: false, import_id: None };
        let ImportOutcome::Imported(id) = import_one(&mut conn, &library_root, &candidate(&source, "image")?, context)? else {
            panic!("expected a new asset");
        };
        let asset = assets::get(&conn, &library_root, id)?.unwrap();
        assert!(asset.is_referenced);
        assert_eq!(
            fs::canonicalize(&asset.original_path).map_err(|e| e.to_string())?,
            fs::canonicalize(&source).map_err(|e| e.to_string())?
        );
        assert!(fs::read_dir(library_root.join(storage::ORIGINALS_DIR)).map_err(|e| e.to_string())?.next().is_none());

        // Purging a referenced asset never deletes the user's file.
        assets::soft_delete(&mut conn, &[id])?;
        assets::purge_deleted(&mut conn, &library_root, true, 30, assets::Disposal::Delete)?;
        assert!(source.exists());
        Ok(())
    }

    #[test]
    fn undecodable_media_is_imported_without_thumbnails() -> Result<(), String> {
        let temp = tempdir().map_err(|e| e.to_string())?;
        let library_root = temp.path().join("library");
        let mut conn = new_library(&library_root)?;
        let video = temp.path().join("clip.mp4");
        let heic = temp.path().join("photo.heic");
        fs::write(&video, b"not really a video").map_err(|e| e.to_string())?;
        fs::write(&heic, b"not really a heic").map_err(|e| e.to_string())?;

        import_one(&mut conn, &library_root, &candidate(&video, "video")?, ImportContext::default())?;
        import_one(&mut conn, &library_root, &candidate(&heic, "image")?, ImportContext::default())?;
        let tiles = assets::list_tiles(&conn, &library_root, &library(), 0, 10)?;
        assert_eq!(tiles.len(), 2);
        assert!(tiles.iter().all(|t| t.thumb_path.is_none()));
        Ok(())
    }

    #[test]
    fn job_records_session_and_folder_albums() -> Result<(), String> {
        let temp = tempdir().map_err(|e| e.to_string())?;
        let library_root = temp.path().join("library");
        drop(new_library(&library_root)?);
        let trip = temp.path().join("Trip 2024");
        fs::create_dir_all(&trip).map_err(|e| e.to_string())?;
        let photo = trip.join("a.png");
        create_test_image(&photo)?;

        let state = ImportState::default();
        state.jobs.lock().unwrap().insert(
            1,
            ImportJobState {
                status: "running".into(),
                files_scanned: 1,
                files_imported: 0,
                duplicates_skipped: 0,
                errors: vec![],
            },
        );
        let options = ImportOptions { album_id: None, albums_from_folders: true };
        run_job(&state, 1, &library_root, vec![candidate(&photo, "image")?], &options, true, |_| {})?;
        assert_eq!(state.jobs.lock().unwrap()[&1].files_imported, 1);

        let conn = db::open(&library_root)?;
        let imports = list_imports(&conn, &library_root)?;
        assert_eq!(imports.len(), 1);
        assert_eq!(imports[0].asset_count, 1);
        let session = AssetQuery::scope(AssetScope::Import { import_id: imports[0].id });
        assert_eq!(assets::count(&conn, &session)?, 1);
        let album = albums::list(&conn)?.into_iter().find(|a| a.name == "Trip 2024").unwrap();
        assert_eq!(album.asset_count, 1);
        Ok(())
    }

    #[test]
    #[ignore = "needs a real HEIC file: set HEIC_SAMPLE"]
    fn decodes_real_heic_sample() -> Result<(), String> {
        let sample = std::path::PathBuf::from(std::env::var("HEIC_SAMPLE").map_err(|e| e.to_string())?);
        let out = std::env::var("HEIC_OUT").map(std::path::PathBuf::from).ok();
        let temp = tempdir().map_err(|e| e.to_string())?;
        let library_root = out.unwrap_or_else(|| temp.path().join("library"));
        let mut conn = new_library(&library_root)?;
        let started = std::time::Instant::now();
        let ImportOutcome::Imported(id) = import_one(&mut conn, &library_root, &candidate(&sample, "image")?, ImportContext::default())? else {
            panic!("expected a new asset");
        };
        let asset = assets::get(&conn, &library_root, id)?.unwrap();
        println!(
            "imported in {:?}: {}x{} camera={:?} captured={:?} thumb={:?} display={}",
            started.elapsed(),
            asset.width.unwrap_or(0),
            asset.height.unwrap_or(0),
            asset.camera_model,
            asset.captured_at,
            asset.thumb_path,
            asset.display_path
        );
        assert!(asset.thumb_path.is_some());
        assert_ne!(asset.display_path, asset.original_path, "HEIC gets a JPEG preview");
        Ok(())
    }
}
