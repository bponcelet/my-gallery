//! Background analysis of library items (place names, then the on-device
//! models of content search and People).
//!
//! State-based like the sync engine: each analyzer records in
//! `asset_analysis` the version it ran with, and the engine processes the
//! items whose recorded version is missing or older, a batch at a time, so it
//! can pause between batches (by the user, or on battery power). Analyzers
//! read local images only (original, preview or thumbnail), so offloaded
//! items are analyzed too.

pub mod power;

use chrono::Local;
use image::DynamicImage;
use rusqlite::Connection;
use serde::Serialize;
use std::{
    path::Path,
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};
use tauri::{Emitter, Manager};

use crate::{
    config::{self, Settings},
    db, duplicates, events, faces, media, places, semantic, sharing, storage,
};

/// Background runs happen at least this often.
const RUN_INTERVAL: Duration = Duration::from_secs(15 * 60);
/// While paused on battery, the power source is checked this often.
const BATTERY_CHECK_INTERVAL: Duration = Duration::from_secs(60);
/// Lets the UI open (and migrate the library) before the first run.
const STARTUP_DELAY: Duration = Duration::from_secs(5);
/// Items per batch: pausing takes effect between batches.
const BATCH_SIZE: i64 = 16;
/// `finish` also runs this often during a run, so results (e.g. people) show
/// up while a large library is still being analyzed.
const FINISH_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// A library item to analyze.
#[derive(Debug, Clone)]
pub struct AnalysisItem {
    pub asset_id: i64,
    pub sha256: String,
    pub media_type: String,
    pub original_key: String,
    pub offloaded: bool,
    /// Clockwise quarter turns applied on display.
    pub rotation: i64,
}

impl AnalysisItem {
    /// The best local image of the item, at most `max_edge` pixels, turned as
    /// displayed: the original if it is a local still image, else its preview,
    /// else its thumbnail (video poster frames, offloaded items).
    pub fn image(&self, root: &Path, max_edge: u32) -> Result<DynamicImage, String> {
        if self.media_type != "video" && !self.offloaded {
            let original = storage::resolve(root, &self.original_key);
            let exif = media::read_exif(&original).unwrap_or_default();
            if let Ok(decoded) = media::decode_image(&original, &exif, Some(max_edge)) {
                return Ok(media::rotate_quarters(media::fit_within(&decoded.image, max_edge), self.rotation));
            }
        }
        let preview = storage::resolve(root, &storage::preview_key(&self.sha256)?);
        if preview.is_file() {
            let decoded = media::decode_image(&preview, &Default::default(), Some(max_edge))?;
            return Ok(media::rotate_quarters(media::fit_within(&decoded.image, max_edge), self.rotation));
        }
        // Thumbnails already include the rotation.
        let thumbnail = storage::resolve(root, &storage::medium_thumb_key(&self.sha256)?);
        let image = image::open(&thumbnail).map_err(|e| format!("Decode {}: {e}", thumbnail.display()))?;
        Ok(media::fit_within(&image, max_edge))
    }
}

pub trait Analyzer: Send + Sync {
    /// Stable identifier, stored in `asset_analysis.kind`.
    fn kind(&self) -> &'static str;
    /// Increase to analyze every item again (new model or algorithm).
    fn version(&self) -> i64;
    /// Whether the analyzer can run: feature enabled and models installed.
    fn ready(&self, settings: &Settings) -> bool;
    /// Analyzes one item and stores the results. An error is recorded on the
    /// item, which is not retried until the version changes.
    fn analyze(&self, conn: &Connection, root: &Path, item: &AnalysisItem) -> Result<(), String>;
    /// Runs after items were analyzed (e.g. grouping faces into people), and
    /// regularly during long runs.
    fn finish(&self, _conn: &mut Connection) -> Result<(), String> {
        Ok(())
    }
}

/// Analyzers of the app, in run order.
fn registered(models_dir: &Path) -> Vec<Box<dyn Analyzer>> {
    vec![
        // Fast (small thumbnails): duplicates are found first.
        Box::new(duplicates::DuplicateAnalyzer),
        Box::new(semantic::ContentAnalyzer { models_dir: models_dir.to_path_buf() }),
        Box::new(faces::FaceAnalyzer { models_dir: models_dir.to_path_buf() }),
    ]
}

const PENDING_FROM: &str = "FROM assets a
     LEFT JOIN asset_analysis x ON x.asset_id = a.id AND x.kind = ?1
     WHERE a.deleted_at IS NULL AND a.sha256 IS NOT NULL AND (x.version IS NULL OR x.version < ?2)";

pub fn pending_count(conn: &Connection, analyzer: &dyn Analyzer) -> Result<u64, String> {
    conn.query_row(
        &format!("SELECT COUNT(*) {PENDING_FROM}"),
        (analyzer.kind(), analyzer.version()),
        |row| row.get::<_, i64>(0),
    )
    .map(|count| count as u64)
    .map_err(|e| format!("Count items to analyze: {e}"))
}

fn pending_batch(conn: &Connection, analyzer: &dyn Analyzer, limit: i64) -> Result<Vec<AnalysisItem>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT a.id, a.sha256, COALESCE(a.media_type, 'image'), a.original_key, a.offloaded, a.rotation
             {PENDING_FROM} ORDER BY a.id DESC LIMIT ?3"
        ))
        .map_err(|e| format!("List items to analyze: {e}"))?;
    let rows = stmt
        .query_map((analyzer.kind(), analyzer.version(), limit), |row| {
            Ok(AnalysisItem {
                asset_id: row.get(0)?,
                sha256: row.get(1)?,
                media_type: row.get(2)?,
                original_key: row.get(3)?,
                offloaded: row.get::<_, i64>(4)? != 0,
                rotation: row.get(5)?,
            })
        })
        .map_err(|e| format!("List items to analyze: {e}"))?;
    rows.collect::<Result<_, _>>()
        .map_err(|e| format!("List items to analyze: {e}"))
}

fn record(conn: &Connection, asset_id: i64, analyzer: &dyn Analyzer, error: Option<&str>) -> Result<(), String> {
    conn.execute(
        "INSERT INTO asset_analysis (asset_id, kind, version, analyzed_at, error) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (asset_id, kind) DO UPDATE SET
           version = excluded.version, analyzed_at = excluded.analyzed_at, error = excluded.error",
        (asset_id, analyzer.kind(), analyzer.version(), Local::now().to_rfc3339(), error),
    )
    .map(|_| ())
    .map_err(|e| format!("Record analysis: {e}"))
}

#[derive(Debug, Default, PartialEq)]
pub struct AnalyzerRun {
    pub analyzed: u64,
    pub failed: u64,
    /// Stopped before the end because `should_continue` said so.
    pub stopped: bool,
}

/// Analyzes every pending item, checking `should_continue` before each batch.
/// Calls `analyzer.finish` every [`FINISH_INTERVAL`] and at the end, then
/// `on_finished`.
pub fn run_analyzer(
    conn: &mut Connection,
    root: &Path,
    analyzer: &dyn Analyzer,
    should_continue: &dyn Fn() -> bool,
    mut on_progress: impl FnMut(u64, u64),
    mut on_finished: impl FnMut(),
) -> Result<AnalyzerRun, String> {
    let total = pending_count(conn, analyzer)?;
    let mut run = AnalyzerRun::default();
    let mut unfinished = 0;
    let mut finished_at = Instant::now();
    let mut finish = |conn: &mut Connection, unfinished: &mut u64, finished_at: &mut Instant| -> Result<(), String> {
        if *unfinished > 0 {
            analyzer.finish(conn)?;
            *unfinished = 0;
            *finished_at = Instant::now();
            on_finished();
        }
        Ok(())
    };
    loop {
        if !should_continue() {
            run.stopped = true;
            break;
        }
        let batch = pending_batch(conn, analyzer, BATCH_SIZE)?;
        if batch.is_empty() {
            break;
        }
        for item in batch {
            // One transaction per item keeps the library writable for the UI.
            let tx = conn.transaction().map_err(|e| format!("Begin analysis: {e}"))?;
            let error = analyzer.analyze(&tx, root, &item).err();
            if let Some(error) = &error {
                eprintln!("[analysis] {} of item {}: {error}", analyzer.kind(), item.asset_id);
                run.failed += 1;
            } else {
                run.analyzed += 1;
                unfinished += 1;
            }
            record(&tx, item.asset_id, analyzer, error.as_deref())?;
            tx.commit().map_err(|e| format!("Commit analysis: {e}"))?;
            on_progress(run.analyzed + run.failed, total.max(run.analyzed + run.failed));
        }
        if finished_at.elapsed() >= FINISH_INTERVAL {
            finish(conn, &mut unfinished, &mut finished_at)?;
        }
    }
    finish(conn, &mut unfinished, &mut finished_at)?;
    Ok(run)
}

// ---------------------------------------------------------------------------
// Background engine
// ---------------------------------------------------------------------------

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct AnalysisStatus {
    /// `idle`, `running`, `paused` (by the user) or `on_battery`.
    pub state: String,
    /// What is running: `places` or an analyzer kind.
    pub task: Option<String>,
    pub done: u64,
    pub total: u64,
    /// Items waiting for a ready analyzer (while idle or paused).
    pub pending: u64,
    /// Items updated by the last run; the UI reloads when it is not zero.
    pub changed: u64,
    pub last_run_at: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Default)]
pub struct AnalysisEngine {
    wake_requested: Mutex<bool>,
    wake: Condvar,
    status: Mutex<AnalysisStatus>,
}

impl AnalysisEngine {
    /// Asks the engine to run as soon as possible (new items, settings or models).
    pub fn wake(&self) {
        *self.wake_requested.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.wake.notify_one();
    }

    pub fn status(&self) -> AnalysisStatus {
        self.status.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set_status(&self, app: &tauri::AppHandle, status: AnalysisStatus) {
        let _ = app.emit("analysis_status", &status);
        *self.status.lock().unwrap_or_else(|e| e.into_inner()) = status;
    }

    /// Waits for a wake-up or the timeout.
    fn sleep(&self, timeout: Duration) {
        let mut requested = self.wake_requested.lock().unwrap_or_else(|e| e.into_inner());
        if !*requested {
            requested = self
                .wake
                .wait_timeout(requested, timeout)
                .map(|(guard, _)| guard)
                .unwrap_or_else(|e| e.into_inner().0);
        }
        *requested = false;
    }
}

/// Why analysis must not run now: `paused` or `on_battery`.
fn blocked(settings: &Settings) -> Option<&'static str> {
    if settings.analysis_paused {
        Some("paused")
    } else if !settings.analyze_on_battery && power::on_battery() {
        Some("on_battery")
    } else {
        None
    }
}

fn run_once(app: &tauri::AppHandle, engine: &AnalysisEngine) -> Result<AnalysisStatus, String> {
    let root = config::library_root(app)?;
    if !root.join(db::DB_FILE).is_file() {
        return Ok(AnalysisStatus { state: "idle".into(), ..Default::default() });
    }
    let mut conn = db::open(&root)?;
    let settings = config::settings(app)?;
    let analyzers: Vec<_> = registered(&config::models_dir(app)?)
        .into_iter()
        .filter(|analyzer| analyzer.ready(&settings))
        .collect();
    let pending = |conn: &Connection| -> Result<u64, String> {
        let mut pending = places::pending_count(conn)?;
        for analyzer in &analyzers {
            pending += pending_count(conn, analyzer.as_ref())?;
        }
        Ok(pending)
    };
    if let Some(state) = blocked(&settings) {
        return Ok(AnalysisStatus { state: state.into(), pending: pending(&conn)?, ..Default::default() });
    }

    let progress = |task: &str, done: u64, total: u64| {
        let status = AnalysisStatus { state: "running".into(), task: Some(task.into()), done, total, ..Default::default() };
        engine.set_status(app, status);
    };
    let mut changed = places::locate_pending(&mut conn, &root, |done, total| progress("places", done, total))?.succeeded;
    let still_allowed = || config::settings(app).map(|settings| blocked(&settings).is_none()).unwrap_or(false);
    let mut stopped = false;
    for analyzer in &analyzers {
        let kind = analyzer.kind();
        let run = run_analyzer(
            &mut conn,
            &root,
            analyzer.as_ref(),
            &still_allowed,
            |done, total| progress(kind, done, total),
            || {
                let _ = app.emit("analysis_finished", kind);
            },
        )?;
        changed += run.analyzed;
        if run.stopped {
            stopped = true;
            break;
        }
    }
    // Events use places and content, so they come last.
    if !stopped && events::refresh(&mut conn, &config::models_dir(app)?, &settings)? {
        changed += 1;
    }
    // Sharing suggestions for recent events with members of a group.
    if !stopped && sharing::suggest(&conn, &root, &config::share_cache_dir(app)?)? > 0 {
        changed += 1;
    }
    let settings = config::settings(app)?;
    let state = blocked(&settings).unwrap_or("idle");
    Ok(AnalysisStatus { state: state.into(), pending: pending(&conn)?, changed, ..Default::default() })
}

/// Starts the background thread: runs shortly after startup, when woken,
/// and every [`RUN_INTERVAL`].
pub fn start(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        std::thread::sleep(STARTUP_DELAY);
        loop {
            let engine = app.state::<AnalysisEngine>();
            let mut status = run_once(&app, &engine).unwrap_or_else(|err| {
                eprintln!("[analysis] {err}");
                AnalysisStatus { state: "idle".into(), last_error: Some(err), ..Default::default() }
            });
            status.last_run_at = Some(Local::now().to_rfc3339());
            let on_battery = status.state == "on_battery";
            engine.set_status(&app, status);
            engine.sleep(if on_battery { BATTERY_CHECK_INTERVAL } else { RUN_INTERVAL });
        }
    });
}

#[cfg(test)]
mod tests;
