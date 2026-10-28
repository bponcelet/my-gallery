//! Sharing events and selections: resized copies for messaging apps
//! (WhatsApp through the system share sheet), folder exports with a
//! browsable HTML gallery (USB drives), groups of people, and suggestions.
//!
//! Nothing is ever sent by the app: it prepares files and opens the share
//! sheet or a folder; the user picks the chat and sends. Hidden and deleted
//! photos are never shared.

pub mod gallery;
#[cfg(windows)]
mod windows_share;

use chrono::{Duration, Local};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::{
    export::{self, ExportFormat, ExportKind, ExportNaming, ExportOptions, ExportSubfolders},
    models::TaskReport,
    storage,
};

/// Longest edge of photos prepared for messaging apps.
pub const MESSAGE_EDGE: u32 = 2048;
const MESSAGE_QUALITY: u8 = 85;
/// WhatsApp sends at most this many photos and videos at once.
pub const MAX_MESSAGE_ITEMS: usize = 100;
/// Videos above this size may be refused by messaging apps.
pub const LARGE_VIDEO_BYTES: u64 = 100 * 1024 * 1024;
/// Only events that ended this recently are suggested for sharing.
const SUGGESTION_DAYS: i64 = 30;
/// Prepared share folders are removed after this long.
const SHARE_CACHE_DAYS: i64 = 2;

/// Visible items among `asset_ids` (in that order); with a group, only the
/// photos where at least one of its members appears.
pub fn shareable(conn: &Connection, asset_ids: &[i64], group_id: Option<i64>) -> Result<Vec<i64>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT a.id FROM assets a WHERE a.id = ?1 AND a.deleted_at IS NULL AND a.hidden = 0
               AND (?2 IS NULL OR a.id IN (
                 SELECT f.asset_id FROM faces f JOIN person_group_members m ON m.person_id = f.person_id
                 WHERE m.group_id = ?2))",
        )
        .map_err(|e| format!("Check shared items: {e}"))?;
    let mut ids = Vec::new();
    for &id in asset_ids {
        if stmt.exists((id, group_id)).map_err(|e| format!("Check shared items: {e}"))? {
            ids.push(id);
        }
    }
    Ok(ids)
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SharePack {
    pub folder: String,
    pub files: Vec<String>,
    pub total_bytes: u64,
    /// File names of videos that may be too large for messaging apps.
    pub large_videos: Vec<String>,
    pub failed: Vec<String>,
}

/// Removes prepared share folders older than [`SHARE_CACHE_DAYS`].
fn clean_share_cache(cache: &Path) {
    let Ok(entries) = fs::read_dir(cache) else { return };
    let limit = std::time::Duration::from_secs((SHARE_CACHE_DAYS * 86_400) as u64);
    for entry in entries.flatten() {
        let old = entry.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|age| age > limit));
        if old {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Writes copies sized for messaging apps: photos at 2048 px (JPEG, without
/// location or other metadata), videos as they are.
pub fn prepare_for_messaging(
    conn: &Connection,
    root: &Path,
    asset_ids: &[i64],
    cache: &Path,
    on_progress: impl FnMut(u64, u64),
) -> Result<SharePack, String> {
    let ids = shareable(conn, asset_ids, None)?;
    if ids.is_empty() {
        return Err("Nothing to share".into());
    }
    if ids.len() > MAX_MESSAGE_ITEMS {
        return Err(format!("At most {MAX_MESSAGE_ITEMS} items can be sent at once"));
    }
    clean_share_cache(cache);
    let folder = cache.join(Local::now().format("%Y%m%d-%H%M%S-%3f").to_string());
    fs::create_dir_all(&folder).map_err(|e| format!("Create {}: {e}", folder.display()))?;
    let options = ExportOptions {
        destination: storage::path_string(&folder),
        kind: ExportKind::Current,
        format: ExportFormat::Jpeg,
        max_edge: Some(MESSAGE_EDGE),
        quality: MESSAGE_QUALITY,
        naming: ExportNaming::Original,
        subfolders: ExportSubfolders::None,
    };
    let report: TaskReport = export::export_assets(conn, root, &ids, &options, on_progress)?;
    let mut files: Vec<PathBuf> = fs::read_dir(&folder)
        .map_err(|e| format!("List {}: {e}", folder.display()))?
        .flatten()
        .map(|entry| entry.path())
        .collect();
    files.sort();
    let mut pack = SharePack {
        folder: storage::path_string(&folder),
        files: files.iter().map(|path| storage::path_string(path)).collect(),
        total_bytes: 0,
        large_videos: Vec::new(),
        failed: report.failed,
    };
    for file in &files {
        let size = fs::metadata(file).map(|m| m.len()).unwrap_or(0);
        pack.total_bytes += size;
        if size > LARGE_VIDEO_BYTES && crate::media::is_video(file) {
            pack.large_videos.push(file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
        }
    }
    Ok(pack)
}

/// How the files were handed over.
#[derive(Serialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ShareMethod {
    /// The system share sheet (WhatsApp is one of its targets).
    ShareSheet,
    /// The folder was opened, to drag the files into the app.
    #[cfg_attr(windows, allow(dead_code))]
    Folder,
}

/// Opens the share sheet of the window with the files (Windows), or shows
/// the folder elsewhere.
pub fn share_files(window: &tauri::WebviewWindow, title: &str, pack: &SharePack) -> Result<ShareMethod, String> {
    #[cfg(windows)]
    {
        let files: Vec<PathBuf> = pack.files.iter().map(PathBuf::from).collect();
        let hwnd = window.hwnd().map_err(|e| format!("Window handle: {e}"))?.0 as isize;
        let items = windows_share::load_items(&files)?;
        let title = title.to_string();
        let (sender, receiver) = std::sync::mpsc::channel();
        window
            .run_on_main_thread(move || {
                let _ = sender.send(windows_share::show(hwnd, &title, items));
            })
            .map_err(|e| format!("Open share sheet: {e}"))?;
        receiver
            .recv()
            .map_err(|e| format!("Open share sheet: {e}"))?
            .map(|_| ShareMethod::ShareSheet)
    }
    #[cfg(not(windows))]
    {
        let _ = (window, title);
        tauri_plugin_opener::open_path(&pack.folder, None::<&str>).map_err(|e| format!("Open folder: {e}"))?;
        Ok(ShareMethod::Folder)
    }
}

// ---------------------------------------------------------------------------
// Groups of people and suggestions
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Automation {
    /// No suggestions.
    Off,
    /// Suggest sharing events where members appear.
    Suggest,
    /// Suggest, with the files already prepared (one click to share).
    Prepare,
}

impl Automation {
    fn as_str(self) -> &'static str {
        match self {
            Automation::Off => "off",
            Automation::Suggest => "suggest",
            Automation::Prepare => "prepare",
        }
    }

    fn parse(text: &str) -> Self {
        match text {
            "suggest" => Automation::Suggest,
            "prepare" => Automation::Prepare,
            _ => Automation::Off,
        }
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct GroupMember {
    pub person_id: i64,
    pub name: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct PersonGroup {
    pub id: i64,
    pub name: String,
    pub automation: Automation,
    pub members: Vec<GroupMember>,
}

pub fn list_groups(conn: &Connection) -> Result<Vec<PersonGroup>, String> {
    let mut groups: Vec<PersonGroup> = {
        let mut stmt = conn
            .prepare("SELECT id, name, automation FROM person_groups ORDER BY name COLLATE NOCASE")
            .map_err(|e| format!("List groups: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(PersonGroup {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    automation: Automation::parse(&row.get::<_, String>(2)?),
                    members: Vec::new(),
                })
            })
            .map_err(|e| format!("List groups: {e}"))?;
        rows.collect::<Result<_, _>>().map_err(|e| format!("List groups: {e}"))?
    };
    let mut stmt = conn
        .prepare(
            "SELECT m.person_id, p.name FROM person_group_members m JOIN people p ON p.id = m.person_id
             WHERE m.group_id = ?1 AND p.name IS NOT NULL ORDER BY p.name COLLATE NOCASE",
        )
        .map_err(|e| format!("List group members: {e}"))?;
    for group in &mut groups {
        let rows = stmt
            .query_map([group.id], |row| Ok(GroupMember { person_id: row.get(0)?, name: row.get(1)? }))
            .map_err(|e| format!("List group members: {e}"))?;
        group.members = rows.collect::<Result<_, _>>().map_err(|e| format!("List group members: {e}"))?;
    }
    Ok(groups)
}

pub fn create_group(conn: &Connection, name: &str) -> Result<i64, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("A group name is required".into());
    }
    conn.execute(
        "INSERT INTO person_groups (name, automation, created_at) VALUES (?1, 'suggest', ?2)",
        (name, Local::now().to_rfc3339()),
    )
    .map_err(|e| format!("Create group: {e}"))?;
    Ok(conn.last_insert_rowid())
}

pub fn rename_group(conn: &Connection, group_id: i64, name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("A group name is required".into());
    }
    conn.execute("UPDATE person_groups SET name = ?1 WHERE id = ?2", (name, group_id))
        .map(|_| ())
        .map_err(|e| format!("Rename group: {e}"))
}

pub fn delete_group(conn: &Connection, group_id: i64) -> Result<(), String> {
    conn.execute_batch(&format!(
        "DELETE FROM share_suggestions WHERE group_id = {group_id};
         DELETE FROM person_group_members WHERE group_id = {group_id};
         DELETE FROM person_groups WHERE id = {group_id};"
    ))
    .map_err(|e| format!("Delete group: {e}"))
}

pub fn set_members(conn: &mut Connection, group_id: i64, person_ids: &[i64]) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| format!("Begin group: {e}"))?;
    tx.execute("DELETE FROM person_group_members WHERE group_id = ?1", [group_id])
        .map_err(|e| format!("Set members: {e}"))?;
    for person in person_ids {
        tx.execute("INSERT OR IGNORE INTO person_group_members (group_id, person_id) VALUES (?1, ?2)", (group_id, person))
            .map_err(|e| format!("Set members: {e}"))?;
    }
    tx.commit().map_err(|e| format!("Commit group: {e}"))
}

/// Changes a group's automation; turning it off drops its open suggestions.
pub fn set_automation(conn: &Connection, group_id: i64, automation: Automation) -> Result<(), String> {
    conn.execute("UPDATE person_groups SET automation = ?1 WHERE id = ?2", (automation.as_str(), group_id))
        .map_err(|e| format!("Set automation: {e}"))?;
    if automation == Automation::Off {
        conn.execute("DELETE FROM share_suggestions WHERE group_id = ?1 AND status IN ('new', 'prepared')", [group_id])
            .map_err(|e| format!("Set automation: {e}"))?;
    }
    Ok(())
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ShareSuggestion {
    pub event_id: i64,
    pub group_id: i64,
    pub group_name: String,
    /// `new` or `prepared` (files ready in `prepared_folder`).
    pub status: String,
    pub prepared_folder: Option<String>,
    /// Photos of the event where a member appears.
    pub asset_count: i64,
}

/// Creates suggestions for recent events where members of a group appear,
/// and prepares the files of groups set to `prepare`. Returns how many
/// suggestions are new.
pub fn suggest(conn: &Connection, root: &Path, cache: &Path) -> Result<usize, String> {
    let since = (Local::now() - Duration::days(SUGGESTION_DAYS)).format("%Y-%m-%d").to_string();
    let created = conn
        .execute(
            "INSERT OR IGNORE INTO share_suggestions (event_id, group_id, status, created_at)
             SELECT DISTINCT e.id, g.id, 'new', ?2
             FROM events e
             JOIN event_assets ea ON ea.event_id = e.id
             JOIN assets a ON a.id = ea.asset_id AND a.deleted_at IS NULL AND a.hidden = 0
             JOIN faces f ON f.asset_id = ea.asset_id
             JOIN person_group_members m ON m.person_id = f.person_id
             JOIN person_groups g ON g.id = m.group_id AND g.automation != 'off'
             WHERE substr(e.end_at, 1, 10) >= ?1",
            (&since, Local::now().to_rfc3339()),
        )
        .map_err(|e| format!("Suggest sharing: {e}"))?;
    // Drop suggestions of events that no longer exist.
    conn.execute("DELETE FROM share_suggestions WHERE event_id NOT IN (SELECT id FROM events)", [])
        .map_err(|e| format!("Suggest sharing: {e}"))?;

    let to_prepare: Vec<(i64, i64)> = {
        let mut stmt = conn
            .prepare(
                "SELECT s.event_id, s.group_id FROM share_suggestions s JOIN person_groups g ON g.id = s.group_id
                 WHERE s.status = 'new' AND g.automation = 'prepare'",
            )
            .map_err(|e| format!("Suggest sharing: {e}"))?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|e| format!("Suggest sharing: {e}"))?;
        rows.collect::<Result<_, _>>().map_err(|e| format!("Suggest sharing: {e}"))?
    };
    for (event_id, group_id) in to_prepare {
        let ids = suggestion_assets(conn, event_id, group_id)?;
        // Large events are exported to a drive by the user instead.
        if ids.is_empty() || ids.len() > MAX_MESSAGE_ITEMS {
            continue;
        }
        match prepare_for_messaging(conn, root, &ids, cache, |_, _| {}) {
            Ok(pack) => {
                conn.execute(
                    "UPDATE share_suggestions SET status = 'prepared', prepared_path = ?1 WHERE event_id = ?2 AND group_id = ?3",
                    (&pack.folder, event_id, group_id),
                )
                .map_err(|e| format!("Suggest sharing: {e}"))?;
            }
            Err(err) => eprintln!("[sharing] prepare event {event_id}: {err}"),
        }
    }
    Ok(created)
}

/// Photos of an event where a member of the group appears, in time order.
pub fn suggestion_assets(conn: &Connection, event_id: i64, group_id: i64) -> Result<Vec<i64>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT a.id FROM event_assets ea
             JOIN assets a ON a.id = ea.asset_id AND a.deleted_at IS NULL AND a.hidden = 0
             JOIN faces f ON f.asset_id = a.id
             JOIN person_group_members m ON m.person_id = f.person_id AND m.group_id = ?2
             WHERE ea.event_id = ?1
             ORDER BY COALESCE(a.captured_at, a.imported_at), a.id",
        )
        .map_err(|e| format!("Read suggestion: {e}"))?;
    let rows = stmt
        .query_map((event_id, group_id), |row| row.get(0))
        .map_err(|e| format!("Read suggestion: {e}"))?;
    rows.collect::<Result<_, _>>().map_err(|e| format!("Read suggestion: {e}"))
}

/// Open suggestions (newest events first).
pub fn list_suggestions(conn: &Connection) -> Result<Vec<ShareSuggestion>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT s.event_id, s.group_id, g.name, s.status, s.prepared_path
             FROM share_suggestions s JOIN person_groups g ON g.id = s.group_id JOIN events e ON e.id = s.event_id
             WHERE s.status IN ('new', 'prepared') AND g.automation != 'off'
             ORDER BY e.start_at DESC, g.name",
        )
        .map_err(|e| format!("List suggestions: {e}"))?;
    let rows: Vec<(i64, i64, String, String, Option<String>)> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)))
        .map_err(|e| format!("List suggestions: {e}"))?
        .collect::<Result<_, _>>()
        .map_err(|e| format!("List suggestions: {e}"))?;
    let mut suggestions = Vec::new();
    for (event_id, group_id, group_name, status, prepared) in rows {
        // A prepared folder may have been cleaned up meanwhile.
        let prepared_folder = prepared.filter(|path| Path::new(path).is_dir());
        let status = if status == "prepared" && prepared_folder.is_none() { "new".to_string() } else { status };
        let asset_count = suggestion_assets(conn, event_id, group_id)?.len() as i64;
        suggestions.push(ShareSuggestion { event_id, group_id, group_name, status, prepared_folder, asset_count });
    }
    Ok(suggestions)
}

/// Marks a suggestion `shared` or `dismissed` (it is not offered again).
pub fn close_suggestion(conn: &Connection, event_id: i64, group_id: i64, status: &str) -> Result<(), String> {
    if !["shared", "dismissed"].contains(&status) {
        return Err(format!("Unknown status {status}"));
    }
    conn.execute(
        "UPDATE share_suggestions SET status = ?1 WHERE event_id = ?2 AND group_id = ?3",
        (status, event_id, group_id),
    )
    .map(|_| ())
    .map_err(|e| format!("Close suggestion: {e}"))
}

/// Files of a prepared suggestion, if still there.
pub fn prepared_pack(folder: &str) -> Result<Option<SharePack>, String> {
    let path = Path::new(folder);
    if !path.is_dir() {
        return Ok(None);
    }
    let mut files: Vec<PathBuf> = fs::read_dir(path)
        .map_err(|e| format!("List {folder}: {e}"))?
        .flatten()
        .map(|entry| entry.path())
        .collect();
    files.sort();
    let total_bytes = files.iter().map(|f| fs::metadata(f).map(|m| m.len()).unwrap_or(0)).sum();
    Ok(Some(SharePack {
        folder: folder.to_string(),
        files: files.iter().map(|f| storage::path_string(f)).collect(),
        total_bytes,
        large_videos: Vec::new(),
        failed: Vec::new(),
    }))
}

/// The name of an existing group, if any (to avoid duplicates in the UI).
pub fn group_named(conn: &Connection, name: &str) -> Result<Option<i64>, String> {
    conn.query_row("SELECT id FROM person_groups WHERE name = ?1 COLLATE NOCASE", [name.trim()], |row| row.get(0))
        .optional()
        .map_err(|e| format!("Find group: {e}"))
}

#[cfg(test)]
mod tests;
