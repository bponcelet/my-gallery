//! Backup and offload of originals to storage targets.
//!
//! The engine is state-based rather than queue-based: every run compares the
//! database with the reachable targets and does what is missing, so work
//! resumes naturally after a crash, sleep or an offline NAS.
//!
//! 1. verify: copies recorded but not yet checksum-verified
//! 2. backup: every asset gets a verified copy on every enabled target
//! 3. snapshot: the database is copied to each target for disaster recovery
//!    (a family folder also exchanges changes with the family: `family`)
//! 4. offload: originals marked for offload are removed locally, only when a
//!    verified copy exists on a reachable target; beyond the space allowed
//!    on this computer, the oldest originals are marked for offload first
//! 5. recall: offloaded originals marked to keep locally are downloaded

pub mod targets;

use chrono::Local;
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Condvar, Mutex},
    time::{Duration, SystemTime},
};
use tauri::{Emitter, Manager};

use crate::{analysis::AnalysisEngine, config, db, faces, family, media, storage, thumbnails};
use targets::Target;

/// Background runs happen at least this often.
const RUN_INTERVAL: Duration = Duration::from_secs(10 * 60);
/// Database snapshots kept per library on each target.
const SNAPSHOTS_KEPT: usize = 5;
const SNAPSHOTS_DIR: &str = "library-snapshots";
/// Local folder for originals fetched back from a target on demand.
pub const CACHE_DIR: &str = "cache";
/// Originals fetched on demand kept in the cache (least recently used first out).
const CACHE_LIMIT: u64 = 2 * 1024 * 1024 * 1024;

/// Items of this library's member: not received from another family member.
pub(crate) const MINE: &str =
    "(a.owner IS NULL OR a.owner = (SELECT value FROM meta WHERE key = 'family_member'))";

/// Preferences of this computer that change what a run does.
#[derive(Debug, Default, Clone)]
pub struct SyncOptions {
    /// Space allowed for originals in the library folder.
    pub local_limit_bytes: Option<u64>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct SyncStatus {
    pub running: bool,
    /// `verify`, `backup`, `offload`, `recall`, `snapshot` or `idle`.
    pub phase: String,
    pub target: Option<String>,
    pub done: u64,
    pub total: u64,
    pub current: Option<String>,
    pub last_run_at: Option<String>,
    pub last_errors: Vec<String>,
}

#[derive(Debug, Default, PartialEq)]
pub struct SyncReport {
    pub verified: u64,
    pub copied: u64,
    pub offloaded: u64,
    pub recalled: u64,
    /// Items shared with the family, and received from it.
    pub shared: u64,
    pub received: u64,
    pub errors: Vec<String>,
}

// ---------------------------------------------------------------------------
// File helpers
// ---------------------------------------------------------------------------

/// Copies `source` to `dest` through a temporary file, then checks the
/// SHA-256 of what was written. Returns the size.
pub(crate) fn copy_verified(source: &Path, dest: &Path, sha256: &str) -> Result<u64, String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Create {}: {e}", parent.display()))?;
    }
    let temp = dest.with_extension("partial");
    let size = fs::copy(source, &temp).map_err(|e| format!("Copy to {}: {e}", dest.display()))?;
    match media::compute_sha256(&temp) {
        Ok(hash) if hash == sha256 => {}
        Ok(_) => {
            let _ = fs::remove_file(&temp);
            return Err(format!("Checksum mismatch after copying to {}", dest.display()));
        }
        Err(err) => {
            let _ = fs::remove_file(&temp);
            return Err(err);
        }
    }
    fs::rename(&temp, dest).map_err(|e| format!("Finish {}: {e}", dest.display()))?;
    Ok(size)
}

fn verified_on(conn: &Connection, asset_id: i64) -> Result<Vec<(i64, String)>, String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT target_id, object_key FROM asset_copies WHERE asset_id = ?1 AND verified_at IS NOT NULL",
        )
        .map_err(|e| format!("Prepare copies: {e}"))?;
    let rows = stmt
        .query_map([asset_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|e| format!("Query copies: {e}"))?;
    rows.collect::<Result<_, _>>()
        .map_err(|e| format!("Read copy: {e}"))
}

/// First reachable target holding a verified copy, with the object path.
pub(crate) fn reachable_copy(conn: &Connection, asset_id: i64, online: &[Target]) -> Result<Option<(Target, PathBuf)>, String> {
    for (target_id, key) in verified_on(conn, asset_id)? {
        if let Some(target) = online.iter().find(|t| t.id == target_id) {
            let path = targets::object_path(target, &key);
            if path.is_file() {
                return Ok(Some((target.clone(), path)));
            }
        }
    }
    Ok(None)
}

pub(crate) fn online_targets(conn: &Connection) -> Result<Vec<Target>, String> {
    Ok(targets::list(conn)?
        .into_iter()
        .filter(|target| targets::check_online(target).is_ok())
        .collect())
}

// ---------------------------------------------------------------------------
// Originals on demand
// ---------------------------------------------------------------------------

/// Local path of an asset's original. Offloaded originals are fetched from a
/// reachable target into the library cache (checksum-verified).
pub fn local_original(conn: &Connection, root: &Path, asset_id: i64) -> Result<PathBuf, String> {
    let (original_key, sha256, offloaded): (String, String, bool) = conn
        .query_row(
            "SELECT original_key, sha256, offloaded FROM assets WHERE id = ?1",
            [asset_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|e| format!("Read asset: {e}"))?
        .ok_or_else(|| format!("Asset {asset_id} not found"))?;
    if !offloaded {
        return Ok(storage::resolve(root, &original_key));
    }
    let cached = storage::resolve(&root.join(CACHE_DIR), &targets::object_key(&sha256, &original_key)?);
    if cached.is_file() {
        touch(&cached);
        return Ok(cached);
    }
    let online = online_targets(conn)?;
    match reachable_copy(conn, asset_id, &online)? {
        Some((_, source)) => {
            copy_verified(&source, &cached, &sha256)?;
            touch(&cached);
            Ok(cached)
        }
        None => {
            let names: Vec<String> = verified_on(conn, asset_id)?
                .into_iter()
                .filter_map(|(id, _)| targets::get(conn, id).ok().flatten().map(|t| t.name))
                .collect();
            Err(format!(
                "The original is stored on {}, which is not reachable right now.",
                if names.is_empty() { "no storage location".into() } else { names.join(", ") }
            ))
        }
    }
}

/// Marks a cached file as just used (copies keep the source's dates).
fn touch(path: &Path) {
    if let Ok(file) = fs::File::options().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

/// Removes the least recently used cached originals beyond `limit` bytes.
pub fn trim_cache(root: &Path, limit: u64) -> Result<u64, String> {
    fn walk(dir: &Path, files: &mut Vec<(SystemTime, u64, PathBuf)>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.metadata() {
                Ok(meta) if meta.is_dir() => walk(&path, files),
                Ok(meta) => files.push((meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), meta.len(), path)),
                Err(_) => {}
            }
        }
    }
    let mut files = Vec::new();
    walk(&root.join(CACHE_DIR), &mut files);
    let mut total: u64 = files.iter().map(|(_, size, _)| size).sum();
    files.sort();
    let mut removed = 0;
    for (_, size, path) in files {
        if total <= limit {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total -= size;
            removed += 1;
        }
    }
    Ok(removed)
}

/// Local path of the image the viewer displays. An offloaded item without a
/// local preview gets one: copied from the storage location when it has one
/// (family folders keep previews), otherwise made from the original, or the
/// original itself when the viewer can show it.
pub fn local_display(conn: &Connection, root: &Path, asset_id: i64) -> Result<PathBuf, String> {
    let (sha256, original_key, offloaded, preview): (String, String, bool, Option<String>) = conn
        .query_row(
            "SELECT a.sha256, a.original_key, a.offloaded,
                    (SELECT rel_path FROM asset_variants v WHERE v.asset_id = a.id AND v.variant_type = 'preview')
             FROM assets a WHERE a.id = ?1",
            [asset_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(|e| format!("Read asset: {e}"))?
        .ok_or_else(|| format!("Asset {asset_id} not found"))?;
    if let Some(path) = preview.map(|key| storage::resolve(root, &key)).filter(|path| path.is_file()) {
        return Ok(path);
    }
    if !offloaded {
        return Ok(storage::resolve(root, &original_key));
    }
    let key = storage::preview_key(&sha256)?;
    let local = storage::resolve_for_write(root, &key)?;
    for target in online_targets(conn)? {
        let remote = storage::resolve(&target.location, &key);
        if remote.is_file() && fs::copy(&remote, &local).is_ok() {
            crate::assets::set_variant(conn, asset_id, "preview", &key)?;
            return Ok(local);
        }
    }
    let original = local_original(conn, root, asset_id)?;
    if !media::needs_preview(&original) {
        return Ok(original);
    }
    let key = thumbnails::write_preview_for(&sha256, &original, root)?;
    crate::assets::set_variant(conn, asset_id, "preview", &key)?;
    Ok(storage::resolve(root, &key))
}

/// Marks originals for offload, oldest first (favorites last), until the
/// originals in the library folder fit in `limit` bytes. Only originals with
/// a verified copy are chosen.
pub fn offload_beyond(conn: &Connection, limit: u64) -> Result<u64, String> {
    let local = summary(conn)?.local_bytes.max(0) as u64;
    if local <= limit {
        return Ok(0);
    }
    let candidates: Vec<(i64, i64)> = {
        let mut stmt = conn
            .prepare(
                "SELECT a.id, COALESCE(a.file_size, 0) FROM assets a
                 WHERE a.offloaded = 0 AND a.offload_requested = 0 AND a.deleted_at IS NULL
                   AND substr(a.original_key, 1, 10) = 'originals/'
                   AND EXISTS (SELECT 1 FROM asset_copies c WHERE c.asset_id = a.id AND c.verified_at IS NOT NULL)
                 ORDER BY a.favorite, COALESCE(a.captured_at, a.imported_at, ''), a.id",
            )
            .map_err(|e| format!("Prepare offload candidates: {e}"))?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|e| format!("Query offload candidates: {e}"))?;
        rows.collect::<Result<_, _>>()
            .map_err(|e| format!("Read offload candidate: {e}"))?
    };
    let mut excess = local - limit;
    let mut marked = 0;
    for (asset_id, size) in candidates {
        if excess == 0 {
            break;
        }
        conn.execute("UPDATE assets SET offload_requested = 1 WHERE id = ?1", [asset_id])
            .map_err(|e| format!("Mark for offload: {e}"))?;
        excess = excess.saturating_sub(size.max(0) as u64);
        marked += 1;
    }
    Ok(marked)
}

pub fn clear_cache(root: &Path) -> Result<(), String> {
    let cache = root.join(CACHE_DIR);
    if cache.exists() {
        fs::remove_dir_all(&cache).map_err(|e| format!("Clear cache: {e}"))?;
    }
    Ok(())
}

/// Marks assets to be offloaded (`true`) or kept on this computer (`false`).
pub fn set_offload(conn: &mut Connection, asset_ids: &[i64], offload: bool) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| format!("Begin offload update: {e}"))?;
    for asset_id in asset_ids {
        tx.execute("UPDATE assets SET offload_requested = ?1 WHERE id = ?2", (offload, asset_id))
            .map_err(|e| format!("Update offload: {e}"))?;
    }
    tx.commit().map_err(|e| format!("Commit offload update: {e}"))
}

#[derive(Serialize, Debug, Default, PartialEq)]
pub struct StorageSummary {
    pub assets: i64,
    pub backed_up: i64,
    pub offloaded: i64,
    pub offload_pending: i64,
    pub recall_pending: i64,
    /// Bytes of originals stored in the library folder.
    pub local_bytes: i64,
}

pub fn summary(conn: &Connection) -> Result<StorageSummary, String> {
    conn.query_row(
        "SELECT COUNT(*),
                SUM(EXISTS (SELECT 1 FROM asset_copies c WHERE c.asset_id = a.id AND c.verified_at IS NOT NULL)),
                SUM(a.offloaded),
                SUM(a.offload_requested = 1 AND a.offloaded = 0),
                SUM(a.offload_requested = 0 AND a.offloaded = 1),
                SUM(CASE WHEN a.offloaded = 0 AND substr(a.original_key, 1, 10) = 'originals/' THEN COALESCE(a.file_size, 0) ELSE 0 END)
         FROM assets a WHERE a.deleted_at IS NULL",
        [],
        |row| {
            Ok(StorageSummary {
                assets: row.get(0)?,
                backed_up: row.get::<_, Option<i64>>(1)?.unwrap_or(0),
                offloaded: row.get::<_, Option<i64>>(2)?.unwrap_or(0),
                offload_pending: row.get::<_, Option<i64>>(3)?.unwrap_or(0),
                recall_pending: row.get::<_, Option<i64>>(4)?.unwrap_or(0),
                local_bytes: row.get::<_, Option<i64>>(5)?.unwrap_or(0),
            })
        },
    )
    .map_err(|e| format!("Storage summary: {e}"))
}

// ---------------------------------------------------------------------------
// Reconciliation
// ---------------------------------------------------------------------------

pub(crate) struct Progress<'a, F: FnMut(&SyncStatus)> {
    status: SyncStatus,
    emit: &'a mut F,
}

impl<F: FnMut(&SyncStatus)> Progress<'_, F> {
    pub(crate) fn phase(&mut self, phase: &str, target: Option<&str>, total: u64) {
        self.status.phase = phase.into();
        self.status.target = target.map(str::to_string);
        self.status.done = 0;
        self.status.total = total;
        self.status.current = None;
        (self.emit)(&self.status);
    }

    pub(crate) fn step(&mut self, current: &str) {
        self.status.done += 1;
        self.status.current = Some(current.to_string());
        (self.emit)(&self.status);
    }
}

fn query_pairs<T: rusqlite::types::FromSql, U: rusqlite::types::FromSql>(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<(i64, T, U, String)>, String> {
    let mut stmt = conn.prepare(sql).map_err(|e| format!("Prepare sync query: {e}"))?;
    let rows = stmt
        .query_map(params, |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
        .map_err(|e| format!("Sync query: {e}"))?;
    rows.collect::<Result<_, _>>()
        .map_err(|e| format!("Sync row: {e}"))
}

fn verify_pending(conn: &Connection, target: &Target, progress: &mut Progress<impl FnMut(&SyncStatus)>, report: &mut SyncReport) -> Result<(), String> {
    let pending: Vec<(i64, String, String, String)> = query_pairs(
        conn,
        "SELECT c.asset_id, c.object_key, a.sha256, a.file_name FROM asset_copies c
         JOIN assets a ON a.id = c.asset_id WHERE c.target_id = ?1 AND c.verified_at IS NULL",
        [target.id],
    )?;
    progress.phase("verify", Some(&target.name), pending.len() as u64);
    for (asset_id, key, sha256, file_name) in pending {
        progress.step(&file_name);
        let matches = media::compute_sha256(&targets::object_path(target, &key)).is_ok_and(|hash| hash == sha256);
        let result = if matches {
            report.verified += 1;
            conn.execute(
                "UPDATE asset_copies SET verified_at = ?1 WHERE asset_id = ?2 AND target_id = ?3",
                (Local::now().to_rfc3339(), asset_id, target.id),
            )
        } else {
            // Not a valid copy: forget it so the backup step copies it again.
            conn.execute(
                "DELETE FROM asset_copies WHERE asset_id = ?1 AND target_id = ?2",
                (asset_id, target.id),
            )
        };
        result.map_err(|e| format!("Record verification: {e}"))?;
    }
    Ok(())
}

/// Copies originals missing on `target`: from the library folder, or for
/// offloaded originals from another reachable target.
fn back_up(conn: &Connection, root: &Path, target: &Target, online: &[Target], progress: &mut Progress<impl FnMut(&SyncStatus)>, report: &mut SyncReport) -> Result<(), String> {
    // Personal locations hold this member's items; the family folder everyone's.
    let missing: Vec<(i64, String, String, String)> = query_pairs(
        conn,
        &format!(
            "SELECT a.id, a.sha256, a.original_key, a.file_name FROM assets a
             WHERE a.deleted_at IS NULL AND a.sha256 IS NOT NULL AND (?2 OR {MINE})
               AND NOT EXISTS (SELECT 1 FROM asset_copies c WHERE c.asset_id = a.id AND c.target_id = ?1)
             ORDER BY a.id"
        ),
        (target.id, target.kind == targets::KIND_FAMILY),
    )?;
    let others: Vec<Target> = online.iter().filter(|t| t.id != target.id).cloned().collect();
    progress.phase("backup", Some(&target.name), missing.len() as u64);
    for (asset_id, sha256, original_key, file_name) in missing {
        progress.step(&file_name);
        let local = storage::resolve(root, &original_key);
        let source = if local.is_file() {
            local
        } else {
            match reachable_copy(conn, asset_id, &others)? {
                Some((_, remote)) => remote,
                None => continue, // Offloaded to a location that is not reachable now.
            }
        };
        let result = targets::object_key(&sha256, &original_key).and_then(|key| {
            let dest = targets::object_path(target, &key);
            // Content-addressed: an identical file may already be there.
            let size = match media::compute_sha256(&dest) {
                Ok(hash) if hash == sha256 => fs::metadata(&dest).map(|m| m.len()).unwrap_or(0),
                _ => copy_verified(&source, &dest, &sha256)?,
            };
            conn.execute(
                "INSERT OR REPLACE INTO asset_copies (asset_id, target_id, object_key, size, verified_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                (asset_id, target.id, &key, size as i64, Local::now().to_rfc3339()),
            )
            .map_err(|e| format!("Record copy: {e}"))
        });
        match result {
            Ok(_) => report.copied += 1,
            Err(err) => report.errors.push(format!("{file_name} → {}: {err}", target.name)),
        }
    }
    Ok(())
}

/// Removes local originals marked for offload once a verified copy is
/// reachable. Images keep (or get) a local preview for display.
fn offload(conn: &Connection, root: &Path, online: &[Target], progress: &mut Progress<impl FnMut(&SyncStatus)>, report: &mut SyncReport) -> Result<(), String> {
    let pending: Vec<(i64, String, String, String)> = query_pairs(
        conn,
        "SELECT a.id, a.sha256, a.original_key, a.file_name FROM assets a
         WHERE a.offload_requested = 1 AND a.offloaded = 0 AND a.deleted_at IS NULL
           AND substr(a.original_key, 1, 10) = 'originals/'",
        [],
    )?;
    progress.phase("offload", None, pending.len() as u64);
    for (asset_id, sha256, original_key, file_name) in pending {
        progress.step(&file_name);
        let Some((target, remote)) = reachable_copy(conn, asset_id, online)? else {
            continue; // Not backed up on a reachable target yet: keep it local.
        };
        let local = storage::resolve(root, &original_key);
        let remote_ok = fs::metadata(&remote)
            .ok()
            .zip(fs::metadata(&local).ok())
            .is_some_and(|(r, l)| r.len() == l.len());
        if !remote_ok {
            report.errors.push(format!("{file_name}: copy on {} does not match, not offloaded", target.name));
            continue;
        }
        if let Err(err) = ensure_preview(conn, root, asset_id, &sha256, &local) {
            report.errors.push(format!("{file_name}: {err}"));
            continue;
        }
        fs::remove_file(&local).map_err(|e| format!("Remove {}: {e}", local.display()))?;
        conn.execute("UPDATE assets SET offloaded = 1 WHERE id = ?1", [asset_id])
            .map_err(|e| format!("Mark offloaded: {e}"))?;
        report.offloaded += 1;
    }
    Ok(())
}

/// Offloaded images are displayed from a local preview; create it if the
/// format did not need one at import.
fn ensure_preview(conn: &Connection, root: &Path, asset_id: i64, sha256: &str, original: &Path) -> Result<(), String> {
    let (media_type, has_preview): (Option<String>, bool) = conn
        .query_row(
            "SELECT media_type, EXISTS (SELECT 1 FROM asset_variants v WHERE v.asset_id = ?1 AND v.variant_type = 'preview')
             FROM assets WHERE id = ?1",
            [asset_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|e| format!("Read asset: {e}"))?;
    if has_preview || media_type.as_deref() == Some("video") {
        return Ok(());
    }
    let key = thumbnails::write_preview_for(sha256, original, root)?;
    crate::assets::set_variant(conn, asset_id, "preview", &key)
}

fn recall(conn: &Connection, root: &Path, online: &[Target], progress: &mut Progress<impl FnMut(&SyncStatus)>, report: &mut SyncReport) -> Result<(), String> {
    let pending: Vec<(i64, String, String, String)> = query_pairs(
        conn,
        "SELECT a.id, a.sha256, a.original_key, a.file_name FROM assets a
         WHERE a.offload_requested = 0 AND a.offloaded = 1",
        [],
    )?;
    progress.phase("recall", None, pending.len() as u64);
    for (asset_id, sha256, original_key, file_name) in pending {
        progress.step(&file_name);
        let Some((_, remote)) = reachable_copy(conn, asset_id, online)? else {
            continue; // Waits until a target holding it is reachable.
        };
        match copy_verified(&remote, &storage::resolve(root, &original_key), &sha256) {
            Ok(_) => {
                conn.execute("UPDATE assets SET offloaded = 0 WHERE id = ?1", [asset_id])
                    .map_err(|e| format!("Mark recalled: {e}"))?;
                report.recalled += 1;
            }
            Err(err) => report.errors.push(format!("{file_name}: {err}")),
        }
    }
    Ok(())
}

/// Copies the database to `<target>/library-snapshots/<library>/` and keeps
/// the most recent snapshots.
fn snapshot(conn: &Connection, target: &Target) -> Result<(), String> {
    let dir = target.location.join(SNAPSHOTS_DIR).join(db::library_uuid(conn)?);
    fs::create_dir_all(&dir).map_err(|e| format!("Create {}: {e}", dir.display()))?;
    let name = format!("library-{}.sqlite", Local::now().format("%Y%m%d-%H%M%S"));
    let temp = dir.join(format!("{name}.partial"));
    let _ = fs::remove_file(&temp);
    conn.execute("VACUUM INTO ?1", [storage::path_string(&temp)])
        .map_err(|e| format!("Snapshot database: {e}"))?;
    // Face data (biometric) never leaves this computer.
    if let Err(err) = faces::strip_from_copy(&temp) {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }
    fs::rename(&temp, dir.join(&name)).map_err(|e| format!("Finish snapshot: {e}"))?;

    let mut snapshots: Vec<PathBuf> = fs::read_dir(&dir)
        .map_err(|e| format!("List snapshots: {e}"))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "sqlite"))
        .collect();
    snapshots.sort();
    let excess = snapshots.len().saturating_sub(SNAPSHOTS_KEPT);
    for old in snapshots.into_iter().take(excess) {
        let _ = fs::remove_file(old);
    }
    Ok(())
}

/// One full pass over all targets. `emit` receives progress updates.
pub fn reconcile(conn: &Connection, root: &Path, options: &SyncOptions, mut emit: impl FnMut(&SyncStatus)) -> Result<SyncReport, String> {
    let mut report = SyncReport::default();
    let mut progress = Progress {
        status: SyncStatus { running: true, ..Default::default() },
        emit: &mut emit,
    };
    let mut online = Vec::new();
    for target in targets::list(conn)?.into_iter().filter(|t| t.enabled) {
        match targets::check_online(&target) {
            Ok(()) => online.push(target),
            Err(reason) => targets::set_sync_result(conn, target.id, Some(&format!("Offline: {reason}")))?,
        }
    }
    for target in &online {
        let errors_before = report.errors.len();
        verify_pending(conn, target, &mut progress, &mut report)?;
        back_up(conn, root, target, &online, &mut progress, &mut report)?;
        if target.kind == targets::KIND_FAMILY {
            if let Err(err) = family::exchange(conn, root, target, &mut progress, &mut report) {
                report.errors.push(format!("{}: {err}", target.name));
            }
        }
        progress.phase("snapshot", Some(&target.name), 1);
        if let Err(err) = snapshot(conn, target) {
            report.errors.push(format!("{}: {err}", target.name));
        }
        let failures = report.errors.len() - errors_before;
        let summary = (failures > 0).then(|| format!("{failures} item(s) could not be backed up"));
        targets::set_sync_result(conn, target.id, summary.as_deref())?;
    }
    if let Some(limit) = options.local_limit_bytes {
        offload_beyond(conn, limit)?;
    }
    offload(conn, root, &online, &mut progress, &mut report)?;
    recall(conn, root, &online, &mut progress, &mut report)?;
    trim_cache(root, CACHE_LIMIT)?;
    Ok(report)
}

// ---------------------------------------------------------------------------
// Background engine
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct SyncEngine {
    wake_requested: Mutex<bool>,
    wake: Condvar,
    status: Mutex<SyncStatus>,
}

impl SyncEngine {
    /// Asks the engine to run as soon as possible.
    pub fn wake(&self) {
        *self.wake_requested.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.wake.notify_one();
    }

    pub fn status(&self) -> SyncStatus {
        self.status.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set_status(&self, app: &tauri::AppHandle, status: SyncStatus) {
        let _ = app.emit("sync_status", &status);
        *self.status.lock().unwrap_or_else(|e| e.into_inner()) = status;
    }
}

fn run_once(app: &tauri::AppHandle) -> Result<SyncReport, String> {
    let root = config::library_root(app)?;
    let conn = db::open(&root)?;
    if targets::list(&conn)?.is_empty() {
        return Ok(SyncReport::default());
    }
    let settings = config::settings(app)?;
    let options = SyncOptions {
        local_limit_bytes: (settings.local_originals_gb > 0).then(|| u64::from(settings.local_originals_gb) * 1_000_000_000),
    };
    let engine = app.state::<SyncEngine>();
    let report = reconcile(&conn, &root, &options, |status| engine.set_status(app, status.clone()))?;
    if report.received > 0 {
        // New family items to analyze.
        app.state::<AnalysisEngine>().wake();
    }
    Ok(report)
}

/// Starts the background thread: runs at startup, when woken, and every
/// [`RUN_INTERVAL`].
pub fn start(app: tauri::AppHandle) {
    std::thread::spawn(move || loop {
        let result = run_once(&app);
        let engine = app.state::<SyncEngine>();
        let last_errors = match result {
            Ok(report) => report.errors,
            Err(err) => vec![err],
        };
        for error in &last_errors {
            eprintln!("[sync] {error}");
        }
        engine.set_status(
            &app,
            SyncStatus {
                running: false,
                phase: "idle".into(),
                last_run_at: Some(Local::now().to_rfc3339()),
                last_errors,
                ..Default::default()
            },
        );
        let mut requested = engine.wake_requested.lock().unwrap_or_else(|e| e.into_inner());
        if !*requested {
            requested = engine
                .wake
                .wait_timeout(requested, RUN_INTERVAL)
                .map(|(guard, _)| guard)
                .unwrap_or_else(|e| e.into_inner().0);
        }
        *requested = false;
    });
}

#[cfg(test)]
mod tests;
