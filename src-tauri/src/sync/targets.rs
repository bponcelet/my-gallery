//! Storage locations ("targets") that hold copies of originals: external
//! drives and NAS shares mounted as folders (SMB/NFS/AFP).
//!
//! A target folder is identified by a marker file holding its UUID, so a
//! changed drive letter, an unmounted share or a different folder is detected
//! as "offline" instead of being mistaken for an empty target.

use chrono::Local;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::{db, storage};

pub const MARKER_FILE: &str = ".mygallery-target.json";
pub const KIND_FOLDER: &str = "folder";
/// The shared folder of a family library (see `family`).
pub const KIND_FAMILY: &str = "family";

#[derive(Serialize, Deserialize)]
struct Marker {
    target_uuid: String,
    created_at: String,
    app: String,
}

#[derive(Debug, Clone)]
pub struct Target {
    pub id: i64,
    pub name: String,
    pub location: PathBuf,
    pub target_uuid: String,
    pub enabled: bool,
    pub kind: String,
}

/// What the Storage settings show for each target.
#[derive(Serialize, Debug, Clone)]
pub struct TargetStatus {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub location: String,
    pub enabled: bool,
    pub online: bool,
    pub offline_reason: Option<String>,
    /// Assets with a verified copy on this target.
    pub verified: i64,
    /// Assets that should have a copy (not deleted).
    pub total: i64,
    pub last_sync_at: Option<String>,
    pub last_error: Option<String>,
}

fn read_marker(location: &Path) -> Option<Marker> {
    let data = fs::read_to_string(location.join(MARKER_FILE)).ok()?;
    serde_json::from_str(&data).ok()
}

fn write_marker(location: &Path, uuid: &str) -> Result<(), String> {
    let marker = Marker {
        target_uuid: uuid.to_string(),
        created_at: Local::now().to_rfc3339(),
        app: "My Gallery".into(),
    };
    let data = serde_json::to_string_pretty(&marker).map_err(|e| format!("Serialize marker: {e}"))?;
    fs::write(location.join(MARKER_FILE), data)
        .map_err(|e| format!("Cannot write to {}: {e}", location.display()))
}

/// `Ok` when the target folder is reachable and is the expected target.
pub fn check_online(target: &Target) -> Result<(), String> {
    if !target.location.is_dir() {
        return Err(format!("{} is not reachable", target.location.display()));
    }
    match read_marker(&target.location) {
        Some(marker) if marker.target_uuid == target.target_uuid => Ok(()),
        Some(_) => Err("The folder belongs to another storage location".into()),
        None => Err("The folder is not a My Gallery storage location (marker file missing)".into()),
    }
}

fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Target> {
    Ok(Target {
        id: row.get(0)?,
        name: row.get(1)?,
        location: PathBuf::from(row.get::<_, String>(2)?),
        target_uuid: row.get(3)?,
        enabled: row.get(4)?,
        kind: row.get(5)?,
    })
}

const TARGET_COLUMNS: &str = "id, name, location, target_uuid, enabled, kind";

pub fn list(conn: &Connection) -> Result<Vec<Target>, String> {
    let mut stmt = conn
        .prepare(&format!("SELECT {TARGET_COLUMNS} FROM storage_targets ORDER BY id"))
        .map_err(|e| format!("Prepare targets: {e}"))?;
    let rows = stmt.query_map([], from_row).map_err(|e| format!("Query targets: {e}"))?;
    rows.collect::<Result<_, _>>()
        .map_err(|e| format!("Read target: {e}"))
}

pub fn get(conn: &Connection, id: i64) -> Result<Option<Target>, String> {
    conn.query_row(
        &format!("SELECT {TARGET_COLUMNS} FROM storage_targets WHERE id = ?1"),
        [id],
        from_row,
    )
    .optional()
    .map_err(|e| format!("Read target: {e}"))
}

/// Object key of an asset's original on a target (`originals/ab/cd/<sha>.<ext>`),
/// also for originals referenced outside the library.
pub fn object_key(sha256: &str, original_key: &str) -> Result<String, String> {
    let ext = Path::new(original_key)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("bin");
    storage::original_key(sha256, ext)
}

pub fn object_path(target: &Target, key: &str) -> PathBuf {
    storage::resolve(&target.location, key)
}

fn paths_overlap(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a.starts_with(&b) || b.starts_with(&a),
        _ => false,
    }
}

/// Registers a folder as a storage target. A folder already used as a target
/// (e.g. the same NAS share re-added after reinstalling) keeps its identity and
/// its existing copies are recorded, to be verified by the next sync.
pub fn add(conn: &Connection, root: &Path, name: &str, location: &Path) -> Result<Target, String> {
    add_of_kind(conn, root, name, location, KIND_FOLDER)
}

pub fn add_of_kind(conn: &Connection, root: &Path, name: &str, location: &Path, kind: &str) -> Result<Target, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the storage location a name".into());
    }
    if !location.is_dir() {
        return Err(format!("{} is not a reachable folder", location.display()));
    }
    if paths_overlap(location, root) {
        return Err("The storage location cannot be inside the library (or contain it)".into());
    }
    let uuid = match read_marker(location) {
        Some(marker) => marker.target_uuid,
        None => {
            let uuid = db::new_uuid();
            write_marker(location, &uuid)?;
            uuid
        }
    };
    let duplicate: Option<String> = conn
        .query_row("SELECT name FROM storage_targets WHERE target_uuid = ?1", [&uuid], |row| row.get(0))
        .optional()
        .map_err(|e| format!("Check targets: {e}"))?;
    if let Some(existing) = duplicate {
        return Err(format!("This folder is already used by “{existing}”"));
    }
    conn.execute(
        "INSERT INTO storage_targets (name, kind, location, target_uuid, enabled, created_at)
         VALUES (?1, ?2, ?3, ?4, 1, ?5)",
        (name, kind, storage::path_string(location), &uuid, Local::now().to_rfc3339()),
    )
    .map_err(|e| format!("Add target: {e}"))?;
    let target = get(conn, conn.last_insert_rowid())?.ok_or("Target missing after insert")?;
    record_existing_copies(conn, &target)?;
    Ok(target)
}

/// The target using this folder, if any.
pub fn find_by_location(conn: &Connection, location: &Path) -> Result<Option<Target>, String> {
    let Some(marker) = read_marker(location) else {
        return Ok(None);
    };
    conn.query_row(
        &format!("SELECT {TARGET_COLUMNS} FROM storage_targets WHERE target_uuid = ?1"),
        [&marker.target_uuid],
        from_row,
    )
    .optional()
    .map_err(|e| format!("Read target: {e}"))
}

pub fn set_kind(conn: &Connection, id: i64, kind: &str) -> Result<(), String> {
    conn.execute("UPDATE storage_targets SET kind = ?1 WHERE id = ?2", (kind, id))
        .map(|_| ())
        .map_err(|e| format!("Update target: {e}"))
}

/// Records originals already present on the target (same size) as
/// unverified copies; the next sync verifies their checksums.
fn record_existing_copies(conn: &Connection, target: &Target) -> Result<(), String> {
    let rows: Vec<(i64, String, String, Option<i64>)> = {
        let mut stmt = conn
            .prepare("SELECT id, sha256, original_key, file_size FROM assets WHERE sha256 IS NOT NULL")
            .map_err(|e| format!("List assets: {e}"))?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
            .map_err(|e| format!("List assets: {e}"))?;
        rows.collect::<Result<_, _>>()
            .map_err(|e| format!("List assets: {e}"))?
    };
    for (asset_id, sha256, original_key, size) in rows {
        let key = object_key(&sha256, &original_key)?;
        let Ok(metadata) = fs::metadata(object_path(target, &key)) else {
            continue;
        };
        if size.is_some_and(|size| size as u64 != metadata.len()) {
            continue;
        }
        conn.execute(
            "INSERT OR IGNORE INTO asset_copies (asset_id, target_id, object_key, size, verified_at)
             VALUES (?1, ?2, ?3, ?4, NULL)",
            (asset_id, target.id, &key, metadata.len() as i64),
        )
        .map_err(|e| format!("Record copy: {e}"))?;
    }
    Ok(())
}

pub fn update(conn: &Connection, id: i64, name: Option<&str>, enabled: Option<bool>) -> Result<(), String> {
    if let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) {
        conn.execute("UPDATE storage_targets SET name = ?1 WHERE id = ?2", (name, id))
            .map_err(|e| format!("Rename target: {e}"))?;
    }
    if let Some(enabled) = enabled {
        conn.execute("UPDATE storage_targets SET enabled = ?1 WHERE id = ?2", (enabled, id))
            .map_err(|e| format!("Update target: {e}"))?;
    }
    Ok(())
}

/// Forgets a target (its files are left untouched). Refused while it holds
/// the only copy of offloaded originals.
pub fn remove(conn: &mut Connection, id: i64) -> Result<(), String> {
    let sole_copies: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM assets a
             WHERE a.offloaded = 1
               AND EXISTS (SELECT 1 FROM asset_copies c WHERE c.asset_id = a.id AND c.target_id = ?1 AND c.verified_at IS NOT NULL)
               AND NOT EXISTS (SELECT 1 FROM asset_copies c WHERE c.asset_id = a.id AND c.target_id != ?1 AND c.verified_at IS NOT NULL)",
            [id],
            |row| row.get(0),
        )
        .map_err(|e| format!("Check offloaded originals: {e}"))?;
    if sole_copies > 0 {
        return Err(format!(
            "{sole_copies} offloaded original(s) are only stored on this location. Download them first (Keep Original on This Computer)."
        ));
    }
    let tx = conn.transaction().map_err(|e| format!("Begin remove target: {e}"))?;
    tx.execute("DELETE FROM asset_copies WHERE target_id = ?1", [id])
        .map_err(|e| format!("Remove copies: {e}"))?;
    tx.execute("DELETE FROM storage_targets WHERE id = ?1", [id])
        .map_err(|e| format!("Remove target: {e}"))?;
    tx.commit().map_err(|e| format!("Commit remove target: {e}"))
}

pub fn set_sync_result(conn: &Connection, id: i64, error: Option<&str>) -> Result<(), String> {
    let synced_at = error.is_none().then(|| Local::now().to_rfc3339());
    conn.execute(
        "UPDATE storage_targets SET last_error = ?1, last_sync_at = COALESCE(?2, last_sync_at) WHERE id = ?3",
        (error, synced_at, id),
    )
    .map_err(|e| format!("Update target status: {e}"))?;
    Ok(())
}

pub fn statuses(conn: &Connection) -> Result<Vec<TargetStatus>, String> {
    let (everyone, mine): (i64, i64) = conn
        .query_row(
            &format!(
                "SELECT COUNT(*), COALESCE(SUM({}), 0) FROM assets a WHERE a.deleted_at IS NULL AND a.sha256 IS NOT NULL",
                super::MINE
            ),
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|e| format!("Count assets: {e}"))?;
    let mut stmt = conn
        .prepare(
            "SELECT t.id, t.name, t.kind, t.location, t.target_uuid, t.enabled, t.last_sync_at, t.last_error,
                    (SELECT COUNT(*) FROM asset_copies c JOIN assets a ON a.id = c.asset_id
                      WHERE c.target_id = t.id AND c.verified_at IS NOT NULL AND a.deleted_at IS NULL)
             FROM storage_targets t ORDER BY t.id",
        )
        .map_err(|e| format!("Prepare target status: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                Target {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    location: PathBuf::from(row.get::<_, String>(3)?),
                    target_uuid: row.get(4)?,
                    enabled: row.get(5)?,
                    kind: row.get(2)?,
                },
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, i64>(8)?,
            ))
        })
        .map_err(|e| format!("Query target status: {e}"))?;
    let mut statuses = Vec::new();
    for row in rows {
        let (target, kind, last_sync_at, last_error, verified) =
            row.map_err(|e| format!("Read target status: {e}"))?;
        let online = check_online(&target);
        let total = if target.kind == KIND_FAMILY { everyone } else { mine };
        statuses.push(TargetStatus {
            id: target.id,
            name: target.name.clone(),
            kind,
            location: storage::path_string(&target.location),
            enabled: target.enabled,
            online: online.is_ok(),
            offline_reason: online.err(),
            verified,
            total,
            last_sync_at,
            last_error,
        });
    }
    Ok(statuses)
}
