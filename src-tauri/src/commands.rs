//! Tauri command handlers.
//!
//! Every command runs off the main thread: light database work uses
//! `#[tauri::command(async)]`, and long-running work (hashing, decoding,
//! copying files) runs on the blocking thread pool through [`blocking`].

use std::{path::PathBuf, sync::atomic::Ordering};
use tauri::{Emitter, Manager, State};

use crate::{
    albums,
    analysis::{AnalysisEngine, AnalysisStatus},
    apple_photos,
    assets::{self, Flag},
    config::{self, Settings},
    db,
    duplicates::{self, DuplicateMerge, DuplicateSet},
    export::{self, ExportOptions},
    import::{self, ImportJobState, ImportState},
    import_jobs::{self, ImportJob, ImportWorker},
    library,
    model_store::{self, ModelDownloads, ModelInfo, ModelProgress},
    semantic,
    faces::{self, AssetFace, PersonSummary},
    family::{self, FamilyStatus},
    events::{self, trips::{self, TripSummary}, EventSummary},
    sharing::{self, gallery::GalleryText, Automation, PersonGroup, ShareMethod, SharePack, ShareSuggestion},
    models::{
        AlbumSummary, AssetNeighbors, AssetQuery, AssetSummary, AssetTile, DateAdjustment,
        Granularity, ImportCandidate, LocatedAsset, TimelineSample, ImportOptions, ImportProgress, ImportScanResult, ImportStatus,
        ImportSummary, LibraryInit, ScanProgress, TaskProgress, TaskReport, ThumbnailRequest,
        TimelineGroup,
    },
    storage,
    sync::{self, targets::{self, TargetStatus}, StorageSummary, SyncEngine, SyncStatus},
    thumbnails,
};

const MAX_PAGE_SIZE: i64 = 2000;

async fn blocking<T, F>(task: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|e| format!("Background task failed: {e}"))?
}

fn library_init(root: PathBuf, asset_count: i64) -> LibraryInit {
    LibraryInit {
        path: storage::path_string(&root),
        asset_count,
    }
}

fn emit_task_progress(app: &tauri::AppHandle, task: &str, done: u64, total: u64) {
    let _ = app.emit("task_progress", TaskProgress { task: task.into(), done, total });
}

/// New items to back up and analyze.
fn library_items_changed(app: &tauri::AppHandle) {
    app.state::<SyncEngine>().wake();
    app.state::<AnalysisEngine>().wake();
}

// ---------------------------------------------------------------------------
// Library and settings
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn init_library(app: tauri::AppHandle) -> Result<LibraryInit, String> {
    blocking(move || {
        let mut settings = config::load(&app)?;
        let root = config::library_root(&app)?;
        let asset_count = library::open_or_create(&root)?;
        let root_string = storage::path_string(&root);
        if settings.library_path.as_deref() != Some(root_string.as_str()) {
            settings.library_path = Some(root_string);
            config::save(&app, &settings)?;
        }
        Ok(library_init(root, asset_count))
    })
    .await
}

#[tauri::command]
pub async fn set_library_path(app: tauri::AppHandle, new_path: String) -> Result<LibraryInit, String> {
    blocking(move || {
        let current = config::library_root(&app)?;
        let moved = library::relocate(&current, &PathBuf::from(new_path))?;
        let mut settings = config::load(&app)?;
        settings.library_path = Some(storage::path_string(&moved));
        config::save(&app, &settings)?;
        let asset_count = library::open_or_create(&moved)?;
        app.state::<AnalysisEngine>().wake();
        Ok(library_init(moved, asset_count))
    })
    .await
}

#[tauri::command]
pub async fn merge_library(app: tauri::AppHandle, library_path: String, source_path: String) -> Result<u64, String> {
    blocking(move || {
        let merged = library::merge(&PathBuf::from(library_path), &PathBuf::from(source_path))?;
        library_items_changed(&app);
        Ok(merged)
    })
    .await
}

#[tauri::command(async)]
pub fn get_settings(app: tauri::AppHandle) -> Result<Settings, String> {
    config::settings(&app)
}

#[tauri::command(async)]
pub fn update_settings(app: tauri::AppHandle, settings: Settings) -> Result<Settings, String> {
    let saved = config::save_settings(&app, settings)?;
    // Pause, resume or battery preference changes.
    app.state::<AnalysisEngine>().wake();
    Ok(saved)
}

// ---------------------------------------------------------------------------
// Browsing
// ---------------------------------------------------------------------------

/// Adds the items matching the search by content (when content search is on).
fn with_content_matches(app: &tauri::AppHandle, conn: &rusqlite::Connection, root: &std::path::Path, mut query: AssetQuery) -> AssetQuery {
    let Some(text) = query.search.clone() else { return query };
    let found = config::settings(app).and_then(|settings| {
        semantic::search(conn, root, &config::models_dir(app)?, &settings, &text)
    });
    match found {
        Ok(matches) => query.content_matches = matches,
        Err(err) => eprintln!("[search] content search failed: {err}"),
    }
    query
}

#[tauri::command(async)]
pub fn count_assets(app: tauri::AppHandle, library_path: String, query: AssetQuery) -> Result<i64, String> {
    let root = PathBuf::from(library_path);
    let conn = db::open(&root)?;
    assets::count(&conn, &with_content_matches(&app, &conn, &root, query))
}

#[tauri::command(async)]
pub fn list_assets(
    app: tauri::AppHandle,
    library_path: String,
    query: AssetQuery,
    offset: i64,
    limit: i64,
) -> Result<Vec<AssetTile>, String> {
    let root = PathBuf::from(library_path);
    let conn = db::open(&root)?;
    let query = with_content_matches(&app, &conn, &root, query);
    assets::list_tiles(&conn, &root, &query, offset.max(0), limit.clamp(0, MAX_PAGE_SIZE))
}

/// Thumbnails of one Years/Months card for its hover preview.
#[tauri::command(async)]
pub fn timeline_samples(
    app: tauri::AppHandle,
    library_path: String,
    query: AssetQuery,
    granularity: Granularity,
    key: String,
    limit: usize,
) -> Result<Vec<TimelineSample>, String> {
    let root = PathBuf::from(library_path);
    let conn = db::open(&root)?;
    let query = with_content_matches(&app, &conn, &root, query);
    assets::timeline_samples(&conn, &root, &query, granularity, &key, limit.clamp(1, 200))
}

/// Items of a view that have GPS coordinates, for the map.
#[tauri::command(async)]
pub fn list_located_assets(app: tauri::AppHandle, library_path: String, query: AssetQuery) -> Result<Vec<LocatedAsset>, String> {
    let root = PathBuf::from(library_path);
    let conn = db::open(&root)?;
    let query = with_content_matches(&app, &conn, &root, query);
    assets::located(&conn, &root, &query)
}

#[tauri::command(async)]
pub fn list_asset_ids(
    app: tauri::AppHandle,
    library_path: String,
    query: AssetQuery,
    offset: i64,
    limit: i64,
) -> Result<Vec<i64>, String> {
    let root = PathBuf::from(library_path);
    let conn = db::open(&root)?;
    let query = with_content_matches(&app, &conn, &root, query);
    assets::list_ids(&conn, &query, offset.max(0), limit.max(0))
}

#[tauri::command(async)]
pub fn get_asset(library_path: String, asset_id: i64) -> Result<Option<AssetSummary>, String> {
    let root = PathBuf::from(library_path);
    assets::get(&db::open(&root)?, &root, asset_id)
}

#[tauri::command(async)]
pub fn get_asset_neighbors(
    app: tauri::AppHandle,
    library_path: String,
    query: AssetQuery,
    asset_id: i64,
) -> Result<AssetNeighbors, String> {
    let root = PathBuf::from(library_path);
    let conn = db::open(&root)?;
    assets::neighbors(&conn, &with_content_matches(&app, &conn, &root, query), asset_id)
}

#[tauri::command(async)]
pub fn get_timeline(
    app: tauri::AppHandle,
    library_path: String,
    query: AssetQuery,
    granularity: Granularity,
    with_covers: bool,
) -> Result<Vec<TimelineGroup>, String> {
    let root = PathBuf::from(library_path);
    let conn = db::open(&root)?;
    let query = with_content_matches(&app, &conn, &root, query);
    assets::timeline_groups(&conn, &root, &query, granularity, with_covers)
}

#[tauri::command(async)]
pub fn list_imports(library_path: String) -> Result<Vec<ImportSummary>, String> {
    let root = PathBuf::from(library_path);
    import::list_imports(&db::open(&root)?, &root)
}

// ---------------------------------------------------------------------------
// Albums
// ---------------------------------------------------------------------------

#[tauri::command(async)]
pub fn list_albums(library_path: String) -> Result<Vec<AlbumSummary>, String> {
    albums::list(&db::open(&PathBuf::from(library_path))?)
}

#[tauri::command(async)]
pub fn create_album(library_path: String, name: String) -> Result<AlbumSummary, String> {
    albums::create(&db::open(&PathBuf::from(library_path))?, &name)
}

#[tauri::command(async)]
pub fn rename_album(library_path: String, album_id: i64, name: String) -> Result<(), String> {
    albums::rename(&db::open(&PathBuf::from(library_path))?, album_id, &name)
}

#[tauri::command(async)]
pub fn delete_album(library_path: String, album_id: i64) -> Result<(), String> {
    albums::delete(&mut db::open(&PathBuf::from(library_path))?, album_id)
}

#[tauri::command(async)]
pub fn add_assets_to_album(library_path: String, album_id: i64, asset_ids: Vec<i64>) -> Result<u64, String> {
    albums::add_assets(&mut db::open(&PathBuf::from(library_path))?, album_id, &asset_ids)
}

#[tauri::command(async)]
pub fn remove_assets_from_album(
    library_path: String,
    album_id: i64,
    asset_ids: Vec<i64>,
) -> Result<u64, String> {
    albums::remove_assets(&mut db::open(&PathBuf::from(library_path))?, album_id, &asset_ids)
}

// ---------------------------------------------------------------------------
// Asset edits
// ---------------------------------------------------------------------------

#[tauri::command(async)]
pub fn delete_assets(library_path: String, asset_ids: Vec<i64>) -> Result<(), String> {
    assets::soft_delete(&mut db::open(&PathBuf::from(library_path))?, &asset_ids)
}

#[tauri::command(async)]
pub fn restore_assets(library_path: String, asset_ids: Vec<i64>) -> Result<(), String> {
    assets::restore(&mut db::open(&PathBuf::from(library_path))?, &asset_ids)
}

#[tauri::command]
pub async fn purge_deleted_assets(app: tauri::AppHandle, library_path: String, purge_all: bool) -> Result<u64, String> {
    blocking(move || {
        let retention_days = config::settings(&app)?.deleted_retention_days;
        let root = PathBuf::from(library_path);
        assets::purge_deleted(&mut db::open(&root)?, &root, purge_all, retention_days, assets::Disposal::Trash)
    })
    .await
}

#[tauri::command(async)]
pub fn set_favorite(library_path: String, asset_ids: Vec<i64>, favorite: bool) -> Result<(), String> {
    assets::set_flag(&mut db::open(&PathBuf::from(library_path))?, &asset_ids, Flag::Favorite, favorite)
}

#[tauri::command(async)]
pub fn set_hidden(library_path: String, asset_ids: Vec<i64>, hidden: bool) -> Result<(), String> {
    assets::set_flag(&mut db::open(&PathBuf::from(library_path))?, &asset_ids, Flag::Hidden, hidden)
}

#[tauri::command]
pub async fn rotate_assets(library_path: String, asset_ids: Vec<i64>, quarters: i64) -> Result<(), String> {
    blocking(move || {
        let root = PathBuf::from(library_path);
        thumbnails::rotate(&mut db::open(&root)?, &root, &asset_ids, quarters)
    })
    .await
}

#[tauri::command(async)]
pub fn update_asset_info(
    library_path: String,
    asset_id: i64,
    title: Option<String>,
    caption: Option<String>,
) -> Result<(), String> {
    assets::update_info(&db::open(&PathBuf::from(library_path))?, asset_id, title, caption)
}

#[tauri::command(async)]
pub fn set_asset_keywords(library_path: String, asset_id: i64, keywords: Vec<String>) -> Result<(), String> {
    assets::update_keywords(&mut db::open(&PathBuf::from(library_path))?, &[asset_id], &keywords, true)
}

#[tauri::command(async)]
pub fn add_keywords(library_path: String, asset_ids: Vec<i64>, keywords: Vec<String>) -> Result<(), String> {
    assets::update_keywords(&mut db::open(&PathBuf::from(library_path))?, &asset_ids, &keywords, false)
}

#[tauri::command(async)]
pub fn list_keywords(library_path: String) -> Result<Vec<String>, String> {
    assets::list_keywords(&db::open(&PathBuf::from(library_path))?)
}

#[tauri::command(async)]
pub fn adjust_dates(library_path: String, asset_ids: Vec<i64>, adjustment: DateAdjustment) -> Result<(), String> {
    assets::adjust_dates(&mut db::open(&PathBuf::from(library_path))?, &asset_ids, &adjustment)
}

// ---------------------------------------------------------------------------
// Import
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn scan_import_sources(
    app: tauri::AppHandle,
    library_path: String,
    sources: Vec<String>,
) -> Result<ImportScanResult, String> {
    blocking(move || {
        let conn = db::open(&PathBuf::from(library_path))?;
        import::scan_sources(&conn, &sources, |files_scanned| {
            let _ = app.emit("scan_progress", ScanProgress { files_scanned });
        })
    })
    .await
}

#[tauri::command]
pub async fn import_clipboard_image(library_path: String, bytes: Vec<u8>) -> Result<i64, String> {
    blocking(move || {
        let root = PathBuf::from(library_path);
        import::import_image_bytes(&mut db::open(&root)?, &root, &bytes)
    })
    .await
}

#[tauri::command(async)]
pub fn import_selected_assets(
    app: tauri::AppHandle,
    state: State<'_, ImportState>,
    library_path: String,
    assets: Vec<ImportCandidate>,
    options: Option<ImportOptions>,
) -> Result<u64, String> {
    let copy_files = config::settings(&app)?.copy_files_on_import;
    let options = options.unwrap_or_default();
    let import_id = state.counter.fetch_add(1, Ordering::SeqCst) + 1;
    state.jobs.lock().map_err(|_| "Lock jobs".to_string())?.insert(
        import_id,
        ImportJobState {
            status: "running".into(),
            files_scanned: assets.len() as u64,
            files_imported: 0,
            duplicates_skipped: 0,
            errors: Vec::new(),
        },
    );

    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<ImportState>();
        let root = PathBuf::from(library_path);
        let result = import::run_job(&state, import_id, &root, assets, &options, copy_files, |job| {
            let _ = app.emit(
                "import_progress",
                ImportProgress {
                    import_id,
                    files_scanned: job.files_scanned,
                    files_imported: job.files_imported,
                    duplicates_skipped: job.duplicates_skipped,
                    errors: job.errors.len() as u64,
                },
            );
        });
        if let Err(error) = result {
            let mut jobs = state.jobs.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(job) = jobs.get_mut(&import_id) {
                job.status = "failed".into();
                job.errors.push(error);
            }
        }
        library_items_changed(&app);
    });
    Ok(import_id)
}

#[tauri::command(async)]
pub fn get_import_status(state: State<'_, ImportState>, import_id: u64) -> Result<ImportStatus, String> {
    let jobs = state.jobs.lock().map_err(|_| "Lock jobs".to_string())?;
    let job = jobs.get(&import_id).ok_or_else(|| "Import not found".to_string())?;
    Ok(ImportStatus {
        import_id,
        status: job.status.clone(),
        files_scanned: job.files_scanned,
        files_imported: job.files_imported,
        duplicates_skipped: job.duplicates_skipped,
        errors: job.errors.clone(),
    })
}

// ---------------------------------------------------------------------------
// Thumbnails and export
// ---------------------------------------------------------------------------

#[tauri::command(async)]
pub fn pending_thumbnails(library_path: String, limit: i64) -> Result<Vec<ThumbnailRequest>, String> {
    let root = PathBuf::from(library_path);
    thumbnails::pending_requests(&db::open(&root)?, &root, limit.clamp(1, 200))
}

#[tauri::command]
pub async fn save_generated_thumbnail(
    library_path: String,
    asset_id: i64,
    bytes: Vec<u8>,
    width: Option<i64>,
    height: Option<i64>,
    duration: Option<f64>,
) -> Result<(), String> {
    blocking(move || {
        let root = PathBuf::from(library_path);
        thumbnails::save_generated(&mut db::open(&root)?, &root, asset_id, &bytes, width, height, duration)
    })
    .await
}

#[tauri::command(async)]
pub fn report_thumbnail_failure(library_path: String, asset_id: i64) -> Result<(), String> {
    thumbnails::mark_failed(&db::open(&PathBuf::from(library_path))?, asset_id)
}

#[tauri::command]
pub async fn rebuild_thumbnails(app: tauri::AppHandle, library_path: String) -> Result<TaskReport, String> {
    blocking(move || {
        let root = PathBuf::from(library_path);
        thumbnails::rebuild_all(&mut db::open(&root)?, &root, |done, total| {
            emit_task_progress(&app, "rebuild_thumbnails", done, total);
        })
    })
    .await
}

#[tauri::command]
pub async fn export_assets(
    app: tauri::AppHandle,
    library_path: String,
    asset_ids: Vec<i64>,
    options: ExportOptions,
) -> Result<TaskReport, String> {
    blocking(move || {
        let root = PathBuf::from(library_path);
        export::export_assets(&db::open(&root)?, &root, &asset_ids, &options, |done, total| {
            emit_task_progress(&app, "export", done, total);
        })
    })
    .await
}

// ---------------------------------------------------------------------------
// Storage locations, backup and offload
// ---------------------------------------------------------------------------

#[tauri::command(async)]
pub fn list_storage_targets(library_path: String) -> Result<Vec<TargetStatus>, String> {
    targets::statuses(&db::open(&PathBuf::from(library_path))?)
}

#[tauri::command(async)]
pub fn add_storage_target(
    app: tauri::AppHandle,
    library_path: String,
    name: String,
    location: String,
) -> Result<(), String> {
    let root = PathBuf::from(library_path);
    targets::add(&db::open(&root)?, &root, &name, &PathBuf::from(location))?;
    app.state::<SyncEngine>().wake();
    Ok(())
}

#[tauri::command(async)]
pub fn update_storage_target(
    app: tauri::AppHandle,
    library_path: String,
    target_id: i64,
    name: Option<String>,
    enabled: Option<bool>,
) -> Result<(), String> {
    targets::update(&db::open(&PathBuf::from(library_path))?, target_id, name.as_deref(), enabled)?;
    app.state::<SyncEngine>().wake();
    Ok(())
}

#[tauri::command(async)]
pub fn remove_storage_target(library_path: String, target_id: i64) -> Result<(), String> {
    targets::remove(&mut db::open(&PathBuf::from(library_path))?, target_id)
}

#[tauri::command(async)]
pub fn sync_now(engine: State<'_, SyncEngine>) {
    engine.wake();
}

#[tauri::command(async)]
pub fn get_sync_status(engine: State<'_, SyncEngine>) -> SyncStatus {
    engine.status()
}

#[tauri::command(async)]
pub fn storage_summary(library_path: String) -> Result<StorageSummary, String> {
    sync::summary(&db::open(&PathBuf::from(library_path))?)
}

/// Offload originals (`true`) or keep them on this computer (`false`).
#[tauri::command(async)]
pub fn set_offload(
    engine: State<'_, SyncEngine>,
    library_path: String,
    asset_ids: Vec<i64>,
    offload: bool,
) -> Result<(), String> {
    sync::set_offload(&mut db::open(&PathBuf::from(library_path))?, &asset_ids, offload)?;
    engine.wake();
    Ok(())
}

/// Local path of the full original, fetched from storage if offloaded.
#[tauri::command]
pub async fn fetch_original(library_path: String, asset_id: i64) -> Result<String, String> {
    blocking(move || {
        let root = PathBuf::from(library_path);
        sync::local_original(&db::open(&root)?, &root, asset_id).map(|path| storage::path_string(&path))
    })
    .await
}

/// Local path of the image the viewer shows, fetched first when needed.
#[tauri::command]
pub async fn prepare_display(library_path: String, asset_id: i64) -> Result<String, String> {
    blocking(move || {
        let root = PathBuf::from(library_path);
        sync::local_display(&db::open(&root)?, &root, asset_id).map(|path| storage::path_string(&path))
    })
    .await
}

#[tauri::command(async)]
pub fn clear_original_cache(library_path: String) -> Result<(), String> {
    sync::clear_cache(&PathBuf::from(library_path))
}

// ---------------------------------------------------------------------------
// Family library
// ---------------------------------------------------------------------------

#[tauri::command(async)]
pub fn family_status(library_path: String) -> Result<FamilyStatus, String> {
    family::status(&db::open(&PathBuf::from(library_path))?)
}

/// Name of the family already set up in a folder, if any.
#[tauri::command(async)]
pub fn family_in_folder(folder: String) -> Option<String> {
    family::family_in(&PathBuf::from(folder))
}

#[tauri::command(async)]
pub fn join_family(
    engine: State<'_, SyncEngine>,
    library_path: String,
    folder: String,
    member_name: String,
    family_name: String,
) -> Result<FamilyStatus, String> {
    let root = PathBuf::from(library_path);
    let status = family::join(&db::open(&root)?, &root, &PathBuf::from(folder), &member_name, &family_name)?;
    engine.wake();
    Ok(status)
}

/// Leaves the family; returns how many items of the others left the library.
#[tauri::command]
pub async fn leave_family(library_path: String) -> Result<u64, String> {
    blocking(move || {
        let root = PathBuf::from(library_path);
        family::leave(&mut db::open(&root)?, &root)
    })
    .await
}

// ---------------------------------------------------------------------------
// Apple Photos library import
// ---------------------------------------------------------------------------

/// Reads a Photos library and reports what an import would bring.
#[tauri::command]
pub async fn scan_photos_library(photos_path: String) -> Result<apple_photos::PhotosLibrarySummary, String> {
    blocking(move || Ok(apple_photos::read(&PathBuf::from(photos_path))?.summary())).await
}

/// Saves a Photos library import as a background job and starts it; it
/// continues when dialogs close and after the app restarts.
#[tauri::command(async)]
pub fn start_photos_import(
    worker: State<'_, ImportWorker>,
    library_path: String,
    photos_path: String,
    options: apple_photos::PhotosImportOptions,
) -> Result<ImportJob, String> {
    let conn = db::open(&PathBuf::from(library_path))?;
    let job_id = import_jobs::create_photos_import(&conn, &PathBuf::from(photos_path), options)?;
    worker.wake();
    import_jobs::get(&conn, job_id)?.ok_or_else(|| "Import job not saved".to_string())
}

#[tauri::command(async)]
pub fn list_import_jobs(library_path: String) -> Result<Vec<ImportJob>, String> {
    import_jobs::list(&db::open(&PathBuf::from(library_path))?)
}

#[tauri::command(async)]
pub fn pause_import_job(library_path: String, job_id: i64) -> Result<(), String> {
    import_jobs::pause(&db::open(&PathBuf::from(library_path))?, job_id)
}

#[tauri::command(async)]
pub fn resume_import_job(worker: State<'_, ImportWorker>, library_path: String, job_id: i64) -> Result<(), String> {
    import_jobs::resume(&db::open(&PathBuf::from(library_path))?, job_id)?;
    worker.wake();
    Ok(())
}

#[tauri::command(async)]
pub fn cancel_import_job(library_path: String, job_id: i64) -> Result<(), String> {
    import_jobs::cancel(&db::open(&PathBuf::from(library_path))?, job_id)
}

// ---------------------------------------------------------------------------
// Background analysis and AI models
// ---------------------------------------------------------------------------

#[tauri::command(async)]
pub fn get_analysis_status(engine: State<'_, AnalysisEngine>) -> AnalysisStatus {
    engine.status()
}

#[tauri::command(async)]
pub fn analyze_now(engine: State<'_, AnalysisEngine>) {
    engine.wake();
}

#[tauri::command(async)]
pub fn list_ai_models(app: tauri::AppHandle, downloads: State<'_, ModelDownloads>) -> Result<Vec<ModelInfo>, String> {
    Ok(model_store::list(&config::models_dir(&app)?, model_store::CATALOG, &downloads))
}

/// Downloads a model (progress in `model_progress` events), then lets the
/// analysis engine use it.
#[tauri::command]
pub async fn download_model(app: tauri::AppHandle, model_id: String) -> Result<(), String> {
    let spec = model_store::find(&model_id)?;
    let dir = config::models_dir(&app)?;
    let Some(cancel) = app.state::<ModelDownloads>().start(spec.id) else {
        return Err(format!("{} is already downloading", spec.name));
    };
    let result = blocking({
        let app = app.clone();
        move || {
            model_store::download(&dir, spec, &cancel, |done, total| {
                let _ = app.emit("model_progress", ModelProgress { id: spec.id.into(), done, total });
            })
        }
    })
    .await;
    app.state::<ModelDownloads>().finish(spec.id);
    result?;
    app.state::<AnalysisEngine>().wake();
    Ok(())
}

// ---------------------------------------------------------------------------
// People
// ---------------------------------------------------------------------------

#[tauri::command(async)]
pub fn list_duplicates(library_path: String) -> Result<Vec<DuplicateSet>, String> {
    let root = PathBuf::from(library_path);
    duplicates::list_sets(&db::open(&root)?, &root)
}

/// Keeps one item of each set; the others go to Recently Deleted.
#[tauri::command(async)]
pub fn merge_duplicates(library_path: String, merges: Vec<DuplicateMerge>) -> Result<(), String> {
    duplicates::merge(&mut db::open(&PathBuf::from(library_path))?, &merges)
}

#[tauri::command(async)]
pub fn dismiss_duplicates(library_path: String, asset_ids: Vec<i64>) -> Result<(), String> {
    duplicates::dismiss(&mut db::open(&PathBuf::from(library_path))?, &asset_ids)
}

#[tauri::command(async)]
pub fn list_people(library_path: String) -> Result<Vec<PersonSummary>, String> {
    let root = PathBuf::from(library_path);
    faces::list_people(&db::open(&root)?, &root)
}

/// Names a person. If another person already has this name, nothing changes
/// and that person's id is returned so the UI can offer to merge.
#[tauri::command(async)]
pub fn rename_person(library_path: String, person_id: i64, name: String) -> Result<Option<i64>, String> {
    let conn = db::open(&PathBuf::from(library_path))?;
    if let Some(existing) = faces::find_by_name(&conn, &name, Some(person_id))? {
        return Ok(Some(existing));
    }
    faces::rename_person(&conn, person_id, &name)?;
    Ok(None)
}

#[tauri::command(async)]
pub fn merge_people(library_path: String, source_ids: Vec<i64>, target_id: i64) -> Result<(), String> {
    faces::merge_people(&mut db::open(&PathBuf::from(library_path))?, &source_ids, target_id)
}

#[tauri::command(async)]
pub fn set_person_hidden(library_path: String, person_id: i64, hidden: bool) -> Result<(), String> {
    faces::set_person_hidden(&db::open(&PathBuf::from(library_path))?, person_id, hidden)
}

#[tauri::command(async)]
pub fn list_asset_faces(library_path: String, asset_id: i64) -> Result<Vec<AssetFace>, String> {
    let root = PathBuf::from(library_path);
    faces::asset_faces(&db::open(&root)?, &root, asset_id)
}

#[tauri::command(async)]
pub fn remove_face_from_person(library_path: String, face_id: i64) -> Result<(), String> {
    faces::remove_face_from_person(&mut db::open(&PathBuf::from(library_path))?, face_id)
}

#[tauri::command(async)]
pub fn name_face(library_path: String, face_id: i64, name: String) -> Result<i64, String> {
    faces::name_face(&mut db::open(&PathBuf::from(library_path))?, face_id, &name)
}

/// Deletes all face data and turns People off.
#[tauri::command]
pub async fn delete_face_data(app: tauri::AppHandle, library_path: String) -> Result<Settings, String> {
    blocking(move || {
        let root = PathBuf::from(library_path);
        let mut settings = config::settings(&app)?;
        settings.people = false;
        let settings = config::save_settings(&app, settings)?;
        faces::delete_all(&db::open(&root)?, &root)?;
        Ok(settings)
    })
    .await
}

// ---------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------

#[tauri::command(async)]
pub fn list_events(library_path: String) -> Result<Vec<EventSummary>, String> {
    let root = PathBuf::from(library_path);
    events::list(&db::open(&root)?, &root)
}

/// Sets an event's title; `null` or empty restores the automatic title.
#[tauri::command(async)]
pub fn rename_event(library_path: String, event_id: i64, title: Option<String>) -> Result<(), String> {
    events::rename(&db::open(&PathBuf::from(library_path))?, event_id, title.as_deref())
}

/// Rebuilds events right away after an edit (cheap when nothing changed).
fn refresh_events(app: &tauri::AppHandle, conn: &mut rusqlite::Connection) -> Result<(), String> {
    events::refresh(conn, &config::models_dir(app)?, &config::settings(app)?).map(|_| ())
}

#[tauri::command]
pub async fn merge_events(app: tauri::AppHandle, library_path: String, event_ids: Vec<i64>) -> Result<i64, String> {
    blocking(move || {
        let mut conn = db::open(&PathBuf::from(library_path))?;
        let merged = events::merge(&mut conn, &event_ids)?;
        refresh_events(&app, &mut conn)?;
        Ok(merged)
    })
    .await
}

/// Photos from `first_asset_id` on become a new event; returns its id.
#[tauri::command]
pub async fn split_event(app: tauri::AppHandle, library_path: String, event_id: i64, first_asset_id: i64) -> Result<i64, String> {
    blocking(move || {
        let mut conn = db::open(&PathBuf::from(library_path))?;
        let created = events::split(&mut conn, event_id, first_asset_id)?;
        refresh_events(&app, &mut conn)?;
        Ok(created)
    })
    .await
}

#[tauri::command]
pub async fn remove_from_event(app: tauri::AppHandle, library_path: String, event_id: i64, asset_ids: Vec<i64>) -> Result<(), String> {
    blocking(move || {
        let mut conn = db::open(&PathBuf::from(library_path))?;
        events::remove_assets(&mut conn, event_id, &asset_ids)?;
        refresh_events(&app, &mut conn)
    })
    .await
}

#[tauri::command(async)]
pub fn list_trips(library_path: String) -> Result<Vec<TripSummary>, String> {
    let root = PathBuf::from(library_path);
    trips::list(&db::open(&root)?, &root)
}

#[tauri::command(async)]
pub fn rename_trip(library_path: String, trip_id: i64, title: Option<String>) -> Result<(), String> {
    trips::rename(&db::open(&PathBuf::from(library_path))?, trip_id, title.as_deref())
}

#[tauri::command(async)]
pub fn set_person_birthday(library_path: String, person_id: i64, birthday: Option<String>) -> Result<(), String> {
    faces::set_birthday(&db::open(&PathBuf::from(library_path))?, person_id, birthday.as_deref())
}

// ---------------------------------------------------------------------------
// Sharing
// ---------------------------------------------------------------------------

/// Items that may be shared (never hidden or deleted ones); with a group,
/// only photos where a member appears.
#[tauri::command(async)]
pub fn shareable_assets(library_path: String, asset_ids: Vec<i64>, group_id: Option<i64>) -> Result<Vec<i64>, String> {
    sharing::shareable(&db::open(&PathBuf::from(library_path))?, &asset_ids, group_id)
}

/// Copies sized for messaging apps (progress as `task_progress` "share").
#[tauri::command]
pub async fn prepare_share(app: tauri::AppHandle, library_path: String, asset_ids: Vec<i64>) -> Result<SharePack, String> {
    blocking(move || {
        let root = PathBuf::from(library_path);
        let cache = config::share_cache_dir(&app)?;
        sharing::prepare_for_messaging(&db::open(&root)?, &root, &asset_ids, &cache, |done, total| {
            emit_task_progress(&app, "share", done, total);
        })
    })
    .await
}

/// Opens the system share sheet with the files (or their folder).
#[tauri::command]
pub async fn share_files(window: tauri::WebviewWindow, title: String, pack: SharePack) -> Result<ShareMethod, String> {
    blocking(move || sharing::share_files(&window, &title, &pack)).await
}

/// Exports a folder with the originals and an HTML gallery; returns it.
#[tauri::command]
pub async fn export_gallery(
    app: tauri::AppHandle,
    library_path: String,
    asset_ids: Vec<i64>,
    destination: String,
    text: GalleryText,
) -> Result<String, String> {
    blocking(move || {
        let root = PathBuf::from(library_path);
        let folder = sharing::gallery::export_gallery(
            &db::open(&root)?,
            &root,
            &asset_ids,
            &PathBuf::from(destination),
            &text,
            |done, total| emit_task_progress(&app, "gallery", done, total),
        )?;
        Ok(storage::path_string(&folder))
    })
    .await
}

#[tauri::command(async)]
pub fn list_groups(library_path: String) -> Result<Vec<PersonGroup>, String> {
    sharing::list_groups(&db::open(&PathBuf::from(library_path))?)
}

#[tauri::command(async)]
pub fn create_group(library_path: String, name: String) -> Result<i64, String> {
    let conn = db::open(&PathBuf::from(library_path))?;
    if sharing::group_named(&conn, &name)?.is_some() {
        return Err(format!("A group named {} already exists", name.trim()));
    }
    sharing::create_group(&conn, &name)
}

#[tauri::command(async)]
pub fn rename_group(library_path: String, group_id: i64, name: String) -> Result<(), String> {
    sharing::rename_group(&db::open(&PathBuf::from(library_path))?, group_id, &name)
}

#[tauri::command(async)]
pub fn delete_group(library_path: String, group_id: i64) -> Result<(), String> {
    sharing::delete_group(&db::open(&PathBuf::from(library_path))?, group_id)
}

#[tauri::command(async)]
pub fn set_group_members(app: tauri::AppHandle, library_path: String, group_id: i64, person_ids: Vec<i64>) -> Result<(), String> {
    sharing::set_members(&mut db::open(&PathBuf::from(library_path))?, group_id, &person_ids)?;
    app.state::<AnalysisEngine>().wake();
    Ok(())
}

#[tauri::command(async)]
pub fn set_group_automation(app: tauri::AppHandle, library_path: String, group_id: i64, automation: Automation) -> Result<(), String> {
    sharing::set_automation(&db::open(&PathBuf::from(library_path))?, group_id, automation)?;
    app.state::<AnalysisEngine>().wake();
    Ok(())
}

#[tauri::command(async)]
pub fn list_share_suggestions(library_path: String) -> Result<Vec<ShareSuggestion>, String> {
    sharing::list_suggestions(&db::open(&PathBuf::from(library_path))?)
}

#[tauri::command(async)]
pub fn suggestion_assets(library_path: String, event_id: i64, group_id: i64) -> Result<Vec<i64>, String> {
    sharing::suggestion_assets(&db::open(&PathBuf::from(library_path))?, event_id, group_id)
}

#[tauri::command(async)]
pub fn prepared_share(folder: String) -> Result<Option<SharePack>, String> {
    sharing::prepared_pack(&folder)
}

/// `shared` or `dismissed`.
#[tauri::command(async)]
pub fn close_share_suggestion(library_path: String, event_id: i64, group_id: i64, status: String) -> Result<(), String> {
    sharing::close_suggestion(&db::open(&PathBuf::from(library_path))?, event_id, group_id, &status)
}

#[tauri::command(async)]
pub fn cancel_model_download(downloads: State<'_, ModelDownloads>, model_id: String) {
    downloads.cancel(&model_id);
}

#[tauri::command(async)]
pub fn delete_model(app: tauri::AppHandle, model_id: String) -> Result<(), String> {
    let spec = model_store::find(&model_id)?;
    // Loaded models keep their files open (and locked on Windows).
    semantic::unload();
    faces::unload();
    events::unload();
    model_store::remove(&config::models_dir(&app)?, spec)
}
