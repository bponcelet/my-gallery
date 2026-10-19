//! Long imports (Apple Photos libraries) as saved jobs run by a background
//! worker: they keep going when dialogs are closed, can be paused, resumed
//! or cancelled, and continue after the app restarts.
//!
//! A job is a row of `import_jobs` in the library. The worker reads the
//! source again, imports its items in a stable order from `done` on, and
//! saves its progress after each item. Pausing or cancelling only changes the
//! row's status; the worker checks it between items.

use chrono::Local;
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Condvar, Mutex},
    time::Duration,
};
use tauri::{Emitter, Manager};

use crate::{
    apple_photos::{self, PhotosImportOptions},
    config, db,
    import::ImportContext,
};

/// Without a wake-up, the worker looks for jobs this often.
const POLL_INTERVAL: Duration = Duration::from_secs(30);
/// Errors kept per job (the first ones).
const MAX_ERRORS: usize = 50;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ImportJob {
    pub id: i64,
    /// `photos_library`.
    pub kind: String,
    pub source: String,
    /// Display name of the source (e.g. the Photos library name).
    pub name: String,
    /// `queued`, `running`, `paused`, `done`, `failed` or `cancelled`.
    pub status: String,
    /// `reading` while the source is read, then `importing`.
    pub phase: Option<String>,
    pub total: i64,
    pub done: i64,
    pub imported: i64,
    pub skipped: i64,
    pub failed: i64,
    pub errors: Vec<String>,
    pub error: Option<String>,
    pub created_at: String,
    pub finished_at: Option<String>,
}

const COLUMNS: &str = "id, kind, source, name, status, phase, total, done, imported, skipped, failed, errors, error,
                       created_at, finished_at";

fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ImportJob> {
    Ok(ImportJob {
        id: row.get(0)?,
        kind: row.get(1)?,
        source: row.get(2)?,
        name: row.get(3)?,
        status: row.get(4)?,
        phase: row.get(5)?,
        total: row.get(6)?,
        done: row.get(7)?,
        imported: row.get(8)?,
        skipped: row.get(9)?,
        failed: row.get(10)?,
        errors: row
            .get::<_, Option<String>>(11)?
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default(),
        error: row.get(12)?,
        created_at: row.get(13)?,
        finished_at: row.get(14)?,
    })
}

pub fn get(conn: &Connection, job_id: i64) -> Result<Option<ImportJob>, String> {
    conn.query_row(&format!("SELECT {COLUMNS} FROM import_jobs WHERE id = ?1"), [job_id], from_row)
        .optional()
        .map_err(|e| format!("Read import job: {e}"))
}

/// Unfinished jobs, then those finished in the last day (newest first).
pub fn list(conn: &Connection) -> Result<Vec<ImportJob>, String> {
    let since = (Local::now() - chrono::Duration::days(1)).to_rfc3339();
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {COLUMNS} FROM import_jobs
             WHERE status IN ('queued', 'running', 'paused') OR finished_at >= ?1
             ORDER BY status NOT IN ('queued', 'running', 'paused'), id DESC"
        ))
        .map_err(|e| format!("List import jobs: {e}"))?;
    let rows = stmt.query_map([since], from_row).map_err(|e| format!("List import jobs: {e}"))?;
    rows.collect::<Result<_, _>>().map_err(|e| format!("List import jobs: {e}"))
}

/// Saves a new Photos library import (the worker starts it).
pub fn create_photos_import(conn: &Connection, photos_path: &Path, options: PhotosImportOptions) -> Result<i64, String> {
    let name = photos_path
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or("Photos Library")
        .to_string();
    let source = crate::storage::path_string(photos_path);
    let active: Option<i64> = conn
        .query_row(
            "SELECT id FROM import_jobs WHERE source = ?1 AND status IN ('queued', 'running', 'paused')",
            [&source],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("Read import jobs: {e}"))?;
    if active.is_some() {
        return Err(format!("{name} is already being imported"));
    }
    conn.execute(
        "INSERT INTO import_jobs (kind, source, name, options, status, total, done, imported, skipped, failed, created_at)
         VALUES ('photos_library', ?1, ?2, ?3, 'queued', 0, 0, 0, 0, 0, ?4)",
        (
            &source,
            &name,
            serde_json::to_string(&options).map_err(|e| e.to_string())?,
            Local::now().to_rfc3339(),
        ),
    )
    .map_err(|e| format!("Save import job: {e}"))?;
    Ok(conn.last_insert_rowid())
}

/// Pauses a queued or running job (the worker stops after the current item).
pub fn pause(conn: &Connection, job_id: i64) -> Result<(), String> {
    set_status_if(conn, job_id, "paused", &["queued", "running"])
}

/// Queues a paused or failed job again; it continues where it stopped.
pub fn resume(conn: &Connection, job_id: i64) -> Result<(), String> {
    set_status_if(conn, job_id, "queued", &["paused", "failed"])?;
    conn.execute("UPDATE import_jobs SET error = NULL WHERE id = ?1", [job_id])
        .map(|_| ())
        .map_err(|e| format!("Resume import: {e}"))
}

/// Stops a job for good; items already imported stay in the library.
pub fn cancel(conn: &Connection, job_id: i64) -> Result<(), String> {
    set_status_if(conn, job_id, "cancelled", &["queued", "running", "paused", "failed"])?;
    conn.execute("UPDATE import_jobs SET finished_at = ?1 WHERE id = ?2", (Local::now().to_rfc3339(), job_id))
        .map(|_| ())
        .map_err(|e| format!("Cancel import: {e}"))
}

fn set_status_if(conn: &Connection, job_id: i64, status: &str, from: &[&str]) -> Result<(), String> {
    let allowed = serde_json::to_string(from).map_err(|e| e.to_string())?;
    let changed = conn
        .execute(
            "UPDATE import_jobs SET status = ?1 WHERE id = ?2 AND status IN (SELECT value FROM json_each(?3))",
            (status, job_id, allowed),
        )
        .map_err(|e| format!("Update import job: {e}"))?;
    if changed == 0 {
        return Err("This import cannot be changed now".into());
    }
    Ok(())
}

fn status_of(conn: &Connection, job_id: i64) -> Result<String, String> {
    conn.query_row("SELECT status FROM import_jobs WHERE id = ?1", [job_id], |row| row.get(0))
        .map_err(|e| format!("Read import job: {e}"))
}

/// The next job to run: an interrupted one first, then the oldest queued.
fn next_job(conn: &Connection) -> Result<Option<i64>, String> {
    conn.query_row(
        "SELECT id FROM import_jobs WHERE status IN ('running', 'queued') ORDER BY status = 'queued', id LIMIT 1",
        [],
        |row| row.get(0),
    )
    .optional()
    .map_err(|e| format!("Read import jobs: {e}"))
}

/// Runs (or continues) a job until it ends or is paused or cancelled.
/// `on_update` receives the job after each step.
pub fn run(conn: &mut Connection, root: &Path, job_id: i64, copy_files: bool, mut on_update: impl FnMut(&ImportJob)) -> Result<(), String> {
    let (source, options, import_id, done, mut errors): (String, String, Option<i64>, i64, Vec<String>) = conn
        .query_row(
            "SELECT source, options, import_id, done, errors FROM import_jobs WHERE id = ?1",
            [job_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get::<_, Option<String>>(4)?
                        .and_then(|json| serde_json::from_str(&json).ok())
                        .unwrap_or_default(),
                ))
            },
        )
        .map_err(|e| format!("Read import job: {e}"))?;
    let options: PhotosImportOptions = serde_json::from_str(&options).map_err(|e| format!("Read import options: {e}"))?;
    let notify = |conn: &Connection, on_update: &mut dyn FnMut(&ImportJob)| {
        if let Ok(Some(job)) = get(conn, job_id) {
            on_update(&job);
        }
    };

    conn.execute("UPDATE import_jobs SET status = 'running', phase = 'reading' WHERE id = ?1", [job_id])
        .map_err(|e| format!("Start import: {e}"))?;
    notify(conn, &mut on_update);
    let library = match apple_photos::read(&PathBuf::from(&source)) {
        Ok(library) => library,
        Err(err) => {
            // The source may be on a disconnected drive: keep the job to retry.
            conn.execute(
                "UPDATE import_jobs SET status = 'failed', phase = NULL, error = ?1 WHERE id = ?2",
                (&err, job_id),
            )
            .map_err(|e| format!("Save import job: {e}"))?;
            notify(conn, &mut on_update);
            return Ok(());
        }
    };
    let items = apple_photos::import_items(&library, &options);
    let import_id = match import_id {
        Some(id) => id,
        None => {
            let id = apple_photos::start_session(conn, items.len() as u64)?;
            conn.execute("UPDATE import_jobs SET import_id = ?1 WHERE id = ?2", (id, job_id))
                .map_err(|e| format!("Save import job: {e}"))?;
            id
        }
    };
    conn.execute(
        "UPDATE import_jobs SET phase = 'importing', total = ?1 WHERE id = ?2",
        (items.len() as i64, job_id),
    )
    .map_err(|e| format!("Save import job: {e}"))?;
    notify(conn, &mut on_update);

    let context = ImportContext { copy_files, import_id: Some(import_id) };
    let mut album_ids = HashMap::new();
    for (index, item) in items.iter().enumerate().skip(done.max(0) as usize) {
        if status_of(conn, job_id)? != "running" {
            // Paused or cancelled: progress is already saved.
            conn.execute("UPDATE import_jobs SET phase = NULL WHERE id = ?1", [job_id])
                .map_err(|e| format!("Save import job: {e}"))?;
            notify(conn, &mut on_update);
            return Ok(());
        }
        let (column, error) = match apple_photos::import_item(conn, root, item, &options, context, &mut album_ids) {
            Ok(true) => ("imported", None),
            Ok(false) => ("skipped", None),
            Err(err) => ("failed", Some(format!("{}: {err}", item.file_name))),
        };
        if let Some(error) = error {
            if errors.len() < MAX_ERRORS {
                errors.push(error);
            }
        }
        conn.execute(
            &format!(
                "UPDATE import_jobs SET done = ?1, {column} = {column} + 1, errors = ?2, updated_at = ?3 WHERE id = ?4"
            ),
            (
                index as i64 + 1,
                serde_json::to_string(&errors).map_err(|e| e.to_string())?,
                Local::now().to_rfc3339(),
                job_id,
            ),
        )
        .map_err(|e| format!("Save import progress: {e}"))?;
        notify(conn, &mut on_update);
    }

    let job = get(conn, job_id)?.ok_or("Import job disappeared")?;
    apple_photos::finish_session(conn, import_id, job.imported as u64, job.skipped as u64, "success")?;
    conn.execute(
        "UPDATE import_jobs SET status = 'done', phase = NULL, finished_at = ?1 WHERE id = ?2",
        (Local::now().to_rfc3339(), job_id),
    )
    .map_err(|e| format!("Finish import: {e}"))?;
    notify(conn, &mut on_update);
    Ok(())
}

// ---------------------------------------------------------------------------
// Worker
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct ImportWorker {
    wake_requested: Mutex<bool>,
    wake: Condvar,
}

impl ImportWorker {
    /// Looks for jobs to run now (new, resumed).
    pub fn wake(&self) {
        *self.wake_requested.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.wake.notify_one();
    }

    fn sleep(&self) {
        let mut requested = self.wake_requested.lock().unwrap_or_else(|e| e.into_inner());
        if !*requested {
            requested = self
                .wake
                .wait_timeout(requested, POLL_INTERVAL)
                .map(|(guard, _)| guard)
                .unwrap_or_else(|e| e.into_inner().0);
        }
        *requested = false;
    }
}

/// Runs the jobs of the current library one after the other.
fn run_pending(app: &tauri::AppHandle) -> Result<(), String> {
    let root = config::library_root(app)?;
    if !root.join(db::DB_FILE).is_file() {
        return Ok(());
    }
    let mut conn = db::open(&root)?;
    while let Some(job_id) = next_job(&conn)? {
        let copy_files = config::settings(app)?.copy_files_on_import;
        let mut last_refresh = std::time::Instant::now();
        let result = run(&mut conn, &root, job_id, copy_files, |job| {
            let _ = app.emit("import_job", job);
            // Let backups and analysis follow a long import as it goes.
            if last_refresh.elapsed() > Duration::from_secs(60) {
                last_refresh = std::time::Instant::now();
                app.state::<crate::analysis::AnalysisEngine>().wake();
            }
        });
        if let Err(err) = result {
            eprintln!("[import] job {job_id}: {err}");
            conn.execute(
                "UPDATE import_jobs SET status = 'failed', phase = NULL, error = ?1 WHERE id = ?2",
                (&err, job_id),
            )
            .map_err(|e| format!("Save import job: {e}"))?;
            if let Ok(Some(job)) = get(&conn, job_id) {
                let _ = app.emit("import_job", &job);
            }
        }
        // New items: back them up and analyze them.
        app.state::<crate::sync::SyncEngine>().wake();
        app.state::<crate::analysis::AnalysisEngine>().wake();
    }
    Ok(())
}

/// Starts the worker thread; it resumes interrupted jobs at startup.
pub fn start(app: tauri::AppHandle) {
    std::thread::spawn(move || loop {
        if let Err(err) = run_pending(&app) {
            eprintln!("[import] {err}");
        }
        app.state::<ImportWorker>().sleep();
    });
}

#[cfg(test)]
mod tests;
