//! Family library: the members of a household share their photos through a
//! shared folder (NAS or common drive). Each member keeps their own library on
//! their computer, with their own settings and offload choices.
//!
//! The family folder is a storage location holding everyone's originals once
//! (by SHA-256), their thumbnails and previews, and one folder per member with
//! numbered change files. A computer only writes its own member's files and
//! reads the others', so no file is written by two computers and no database
//! is opened over the network.
//!
//! ```text
//! <family folder>/
//!   .mygallery-family.json         family id and name
//!   .mygallery-target.json         storage location marker
//!   originals/ thumbs-small/ thumbs-medium/ previews/
//!   members/<member>/profile.json  member name
//!   members/<member>/changes/000000001.json, 000000002.json…
//! ```
//!
//! A change sets fields of an item (a photo by SHA-256, or `album:<uuid>`)
//! and carries the photo's details when it is new to the family. Every item
//! not hidden is shared. Fields are last-writer-wins by stamp
//! (`<UTC time>|<member>`), except face names, which are merged. For each
//! shared field, the library keeps the value it had at the last exchange
//! (`family_state`): a different value now is a local edit to publish, and a
//! newer stamp received is applied to the library.
//!
//! Hidden and favorite flags stay personal. Faces are found by each computer
//! (biometric data never leaves it); only the names of faces and their
//! positions in photos are shared.

use chrono::{Duration, Local, Utc};
use rusqlite::{Connection, OptionalExtension, ToSql};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use crate::{
    assets::{self, CaptureInfo, NewAsset},
    db, faces, places, storage,
    sync::{
        targets::{self, Target},
        Progress, SyncReport, SyncStatus,
    },
    thumbnails,
};

pub const MARKER_FILE: &str = ".mygallery-family.json";
const MEMBERS_DIR: &str = "members";
const CHANGES_DIR: &str = "changes";
const PROFILE_FILE: &str = "profile.json";
/// Changes written per file (each file is applied in one transaction).
const CHANGES_PER_FILE: usize = 500;
/// Days a deleted item stays in the family folder before its files go.
const BIN_DAYS: i64 = 30;
const ALBUM_PREFIX: &str = "album:";
/// Fields merged last-writer-wins; `faces` is merged by position.
const FIELDS: [&str; 8] = ["title", "caption", "date", "location", "keywords", "rotation", "albums", "deleted"];
const FACES: &str = "faces";
/// Local bookkeeping in `family_state`, never published.
const OBJECT: &str = "_object";
const PURGED: &str = "_purged";
/// Overlap (intersection over union) for a received face name to match a face.
const FACE_MATCH: f64 = 0.4;

#[derive(Serialize, Deserialize)]
struct FamilyMarker {
    family_uuid: String,
    name: String,
    created_at: String,
    app: String,
}

#[derive(Serialize, Deserialize)]
struct Profile {
    member: String,
    name: String,
    joined_at: String,
}

#[derive(Serialize, Deserialize, Debug)]
struct ChangeFile {
    member: String,
    seq: u64,
    stamp: String,
    changes: Vec<Change>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct Change {
    item: String,
    /// Details of a photo new to the family.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    asset: Option<SharedAsset>,
    #[serde(default)]
    fields: BTreeMap<String, Value>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct SharedAsset {
    /// Key of the original in the family folder.
    original: String,
    media_type: String,
    format: Option<String>,
    file_name: String,
    width: Option<i64>,
    height: Option<i64>,
    duration: Option<f64>,
    file_size: i64,
    camera_make: Option<String>,
    camera_model: Option<String>,
    lens_model: Option<String>,
    f_number: Option<f64>,
    exposure_time: Option<f64>,
    iso: Option<i64>,
    focal_length: Option<f64>,
    imported_at: String,
    /// Quarter turns already applied to the shared thumbnails.
    rotation: i64,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct FamilyMember {
    pub id: i64,
    pub name: String,
    pub is_me: bool,
    /// Items in this library shared by the member (for this computer's
    /// member, also those not shared yet).
    pub items: i64,
}

#[derive(Serialize, Debug, Clone, Default, PartialEq)]
pub struct FamilyStatus {
    pub joined: bool,
    pub name: Option<String>,
    pub folder: Option<String>,
    pub online: bool,
    pub offline_reason: Option<String>,
    pub members: Vec<FamilyMember>,
    /// Items of this library not shared yet (waiting for their backup).
    pub waiting: i64,
    pub last_exchange_at: Option<String>,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn meta(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| row.get(0))
        .optional()
        .map_err(|e| format!("Read {key}: {e}"))
}

fn set_meta(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        (key, value),
    )
    .map(|_| ())
    .map_err(|e| format!("Save {key}: {e}"))
}

/// This library's member id, when it is in a family.
pub fn member(conn: &Connection) -> Result<Option<String>, String> {
    meta(conn, "family_member")
}

fn stamp_at(time: chrono::DateTime<Utc>, member: &str) -> String {
    format!("{}|{member}", time.format("%Y-%m-%dT%H:%M:%S%.3fZ"))
}

fn new_stamp(member: &str) -> String {
    stamp_at(Utc::now(), member)
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

/// Writes through a temporary file, so readers never see a partial file.
fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Create {}: {e}", parent.display()))?;
    }
    let data = serde_json::to_vec(value).map_err(|e| format!("Serialize {}: {e}", path.display()))?;
    let temp = path.with_extension("partial");
    fs::write(&temp, data).map_err(|e| format!("Write {}: {e}", path.display()))?;
    fs::rename(&temp, path).map_err(|e| format!("Finish {}: {e}", path.display()))
}

/// Copies a file unless the destination exists (files are named by content).
fn copy_missing(source: &Path, dest: &Path) -> Result<bool, String> {
    if dest.is_file() || !source.is_file() {
        return Ok(dest.is_file());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Create {}: {e}", parent.display()))?;
    }
    let temp = dest.with_extension("partial");
    fs::copy(source, &temp).map_err(|e| format!("Copy to {}: {e}", dest.display()))?;
    fs::rename(&temp, dest).map_err(|e| format!("Finish {}: {e}", dest.display()))?;
    Ok(true)
}

fn read_marker(folder: &Path) -> Option<FamilyMarker> {
    read_json(&folder.join(MARKER_FILE))
}

fn member_dir(folder: &Path, member: &str) -> PathBuf {
    folder.join(MEMBERS_DIR).join(member)
}

/// The family already set up in a folder, by name.
pub fn family_in(folder: &Path) -> Option<String> {
    read_marker(folder).map(|marker| marker.name)
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::Number(n) => n.as_i64() == Some(0),
        Value::Array(items) => items.is_empty(),
        Value::String(text) => text.is_empty(),
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Joining and leaving
// ---------------------------------------------------------------------------

/// Joins the family set up in `folder`, or sets one up there (named
/// `family_name`). This library's items are shared from the next backup.
pub fn join(conn: &Connection, root: &Path, folder: &Path, member_name: &str, family_name: &str) -> Result<FamilyStatus, String> {
    let member_name = member_name.trim();
    if member_name.is_empty() {
        return Err("Enter your name".into());
    }
    if member(conn)?.is_some() {
        return Err("This library is already in a family. Leave it first.".into());
    }
    if !folder.is_dir() {
        return Err(format!("{} is not a reachable folder", folder.display()));
    }
    let marker = match read_marker(folder) {
        Some(marker) => marker,
        None => {
            let name = family_name.trim();
            let marker = FamilyMarker {
                family_uuid: db::new_uuid(),
                name: if name.is_empty() { "Family".into() } else { name.into() },
                created_at: Local::now().to_rfc3339(),
                app: "My Gallery".into(),
            };
            write_json(&folder.join(MARKER_FILE), &marker)?;
            marker
        }
    };
    let target = match targets::find_by_location(conn, folder)? {
        Some(target) => {
            targets::set_kind(conn, target.id, targets::KIND_FAMILY)?;
            target
        }
        None => targets::add_of_kind(conn, root, &marker.name, folder, targets::KIND_FAMILY)?,
    };
    let member = db::new_uuid()[..12].to_string();
    write_json(
        &member_dir(folder, &member).join(PROFILE_FILE),
        &Profile { member: member.clone(), name: member_name.into(), joined_at: Local::now().to_rfc3339() },
    )?;
    let tx = conn.unchecked_transaction().map_err(|e| format!("Begin join: {e}"))?;
    set_meta(&tx, "family_uuid", &marker.family_uuid)?;
    set_meta(&tx, "family_name", &marker.name)?;
    set_meta(&tx, "family_target", &target.id.to_string())?;
    set_meta(&tx, "family_member", &member)?;
    tx.execute("INSERT INTO family_members (member, name) VALUES (?1, ?2)", (&member, member_name))
        .map_err(|e| format!("Add member: {e}"))?;
    tx.commit().map_err(|e| format!("Commit join: {e}"))?;
    status(conn)
}

/// Leaves the family: the other members' items leave this library (they stay
/// in the family folder), this library's items stay, and the family folder
/// remains a storage location (it may hold offloaded originals). Returns the
/// number of items removed.
pub fn leave(conn: &mut Connection, root: &Path) -> Result<u64, String> {
    let me = member(conn)?.ok_or("This library is not in a family")?;
    let others: Vec<i64> = {
        let mut stmt = conn
            .prepare("SELECT id FROM assets WHERE owner IS NOT NULL AND owner != ?1")
            .map_err(|e| format!("List family items: {e}"))?;
        let rows = stmt.query_map([&me], |row| row.get(0)).map_err(|e| format!("List family items: {e}"))?;
        rows.collect::<Result<_, _>>().map_err(|e| format!("List family items: {e}"))?
    };
    assets::purge(conn, root, &others, assets::Disposal::Delete)?;
    let target: Option<i64> = meta(conn, "family_target")?.and_then(|id| id.parse().ok());
    let tx = conn.transaction().map_err(|e| format!("Begin leave: {e}"))?;
    tx.execute_batch(
        "UPDATE assets SET owner = NULL WHERE owner IS NOT NULL;
         DELETE FROM family_state;
         DELETE FROM family_members;
         DELETE FROM family_face_names;
         DELETE FROM meta WHERE key LIKE 'family\\_%' ESCAPE '\\';",
    )
    .map_err(|e| format!("Leave family: {e}"))?;
    if let Some(id) = target {
        targets::set_kind(&tx, id, targets::KIND_FOLDER)?;
    }
    tx.commit().map_err(|e| format!("Commit leave: {e}"))?;
    Ok(others.len() as u64)
}

pub fn status(conn: &Connection) -> Result<FamilyStatus, String> {
    let Some(me) = member(conn)? else {
        return Ok(FamilyStatus::default());
    };
    let target = match meta(conn, "family_target")?.and_then(|id| id.parse().ok()) {
        Some(id) => targets::get(conn, id)?,
        None => None,
    };
    let online = target.as_ref().map(targets::check_online);
    let members = {
        let mut stmt = conn
            .prepare(
                "SELECT m.id, m.name, m.member = ?1,
                        (SELECT COUNT(*) FROM assets a WHERE a.deleted_at IS NULL AND a.hidden = 0
                           AND COALESCE(a.owner, ?1) = m.member)
                 FROM family_members m ORDER BY m.member != ?1, m.name COLLATE NOCASE",
            )
            .map_err(|e| format!("List members: {e}"))?;
        let rows = stmt
            .query_map([&me], |row| {
                Ok(FamilyMember { id: row.get(0)?, name: row.get(1)?, is_me: row.get(2)?, items: row.get(3)? })
            })
            .map_err(|e| format!("List members: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| format!("List members: {e}"))?
    };
    let waiting: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM assets WHERE owner IS NULL AND deleted_at IS NULL AND hidden = 0",
            [],
            |row| row.get(0),
        )
        .map_err(|e| format!("Count waiting items: {e}"))?;
    Ok(FamilyStatus {
        joined: true,
        name: meta(conn, "family_name")?,
        folder: target.as_ref().map(|t| storage::path_string(&t.location)),
        online: matches!(online, Some(Ok(()))),
        offline_reason: match online {
            Some(Err(reason)) => Some(reason),
            Some(Ok(())) => None,
            None => Some("The family folder is not a storage location anymore".into()),
        },
        members,
        waiting,
        last_exchange_at: meta(conn, "family_last_exchange")?,
    })
}

// ---------------------------------------------------------------------------
// Fields of items
// ---------------------------------------------------------------------------

type Fields = BTreeMap<String, Value>;

struct LocalItem {
    asset_id: i64,
    sha256: String,
    fields: Fields,
}

const ITEM_SELECT: &str = "SELECT a.id, a.sha256, a.title, a.caption, a.captured_at, a.latitude, a.longitude,
       a.rotation, a.deleted_at IS NOT NULL,
       (SELECT json_group_array(k.name) FROM asset_keywords ak JOIN keywords k ON k.id = ak.keyword_id
         WHERE ak.asset_id = a.id),
       (SELECT json_group_array(al.uuid) FROM album_assets aa JOIN albums al ON al.id = aa.album_id
         WHERE aa.asset_id = a.id AND al.uuid IS NOT NULL),
       (SELECT json_group_array(json_array(f.x, f.y, f.width, f.height, p.name)) FROM faces f
         JOIN people p ON p.id = f.person_id WHERE f.asset_id = a.id AND p.name IS NOT NULL)
     FROM assets a";

fn sorted_json(text: Option<String>) -> Value {
    let mut items: Vec<Value> = text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    items.sort_by_key(|item| item.to_string());
    Value::Array(items)
}

/// The shared fields of the items matching `condition`, as published.
fn local_items(conn: &Connection, condition: &str, params: &[&dyn ToSql]) -> Result<Vec<LocalItem>, String> {
    let mut stmt = conn
        .prepare(&format!("{ITEM_SELECT} {condition}"))
        .map_err(|e| format!("Prepare shared fields: {e}"))?;
    let rows = stmt
        .query_map(params, |row| {
            let location = match (row.get::<_, Option<f64>>(5)?, row.get::<_, Option<f64>>(6)?) {
                (Some(latitude), Some(longitude)) => json!([latitude, longitude]),
                _ => Value::Null,
            };
            let fields: Fields = [
                ("title", json!(row.get::<_, Option<String>>(2)?)),
                ("caption", json!(row.get::<_, Option<String>>(3)?)),
                ("date", json!(row.get::<_, Option<String>>(4)?)),
                ("location", location),
                ("rotation", json!(row.get::<_, i64>(7)?)),
                ("deleted", json!(row.get::<_, bool>(8)?)),
                ("keywords", sorted_json(row.get(9)?)),
                ("albums", sorted_json(row.get(10)?)),
                (FACES, sorted_json(row.get(11)?)),
            ]
            .into_iter()
            .map(|(field, value)| (field.to_string(), value))
            .collect();
            Ok(LocalItem { asset_id: row.get(0)?, sha256: row.get(1)?, fields })
        })
        .map_err(|e| format!("Read shared fields: {e}"))?;
    rows.collect::<Result<_, _>>().map_err(|e| format!("Read shared fields: {e}"))
}

/// `(value, stamp)` of a field at the last exchange.
fn state(conn: &Connection, item: &str, field: &str) -> Result<Option<(Option<String>, String)>, String> {
    conn.prepare_cached("SELECT value, stamp FROM family_state WHERE item = ?1 AND field = ?2")
        .and_then(|mut stmt| stmt.query_row((item, field), |row| Ok((row.get(0)?, row.get(1)?))).optional())
        .map_err(|e| format!("Read family state: {e}"))
}

fn set_state(conn: &Connection, item: &str, field: &str, value: &str, stamp: &str) -> Result<(), String> {
    conn.prepare_cached(
        "INSERT INTO family_state (item, field, value, stamp) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(item, field) DO UPDATE SET value = excluded.value, stamp = excluded.stamp",
    )
    .and_then(|mut stmt| stmt.execute((item, field, value, stamp)))
    .map(|_| ())
    .map_err(|e| format!("Save family state: {e}"))
}

// ---------------------------------------------------------------------------
// Exchange
// ---------------------------------------------------------------------------

/// Publishes this library's new items and edits to the family folder, then
/// applies the other members' changes. Runs during the sync, after the
/// backup to the family folder.
pub(crate) fn exchange(
    conn: &Connection,
    root: &Path,
    target: &Target,
    progress: &mut Progress<impl FnMut(&SyncStatus)>,
    report: &mut SyncReport,
) -> Result<(), String> {
    let Some(me) = member(conn)? else {
        return Ok(());
    };
    let marker = read_marker(&target.location).ok_or("The family folder has no family marker")?;
    if Some(&marker.family_uuid) != meta(conn, "family_uuid")?.as_ref() {
        return Err("The folder belongs to another family".into());
    }
    let profile = member_dir(&target.location, &me).join(PROFILE_FILE);
    if !profile.is_file() {
        let name: String = conn
            .query_row("SELECT name FROM family_members WHERE member = ?1", [&me], |row| row.get(0))
            .map_err(|e| format!("Read member name: {e}"))?;
        write_json(&profile, &Profile { member: me.clone(), name, joined_at: Local::now().to_rfc3339() })?;
    }
    refresh_members(conn, &target.location)?;
    publish_edits(conn, target, &me)?;
    report.shared += publish_new_items(conn, root, target, &me, progress)?;
    let received = receive(conn, root, target, &me, progress, report)?;
    report.received += received;
    // Names received now or earlier, for faces found since.
    apply_face_names(conn)?;
    clean_bin(conn, target, &me, &stamp_at(Utc::now() - Duration::days(BIN_DAYS), ""))?;
    set_meta(conn, "family_last_exchange", &Local::now().to_rfc3339())
}

/// Member names, from their profiles.
fn refresh_members(conn: &Connection, folder: &Path) -> Result<(), String> {
    let Ok(entries) = fs::read_dir(folder.join(MEMBERS_DIR)) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        if let Some(profile) = read_json::<Profile>(&entry.path().join(PROFILE_FILE)) {
            conn.execute(
                "INSERT INTO family_members (member, name) VALUES (?1, ?2)
                 ON CONFLICT(member) DO UPDATE SET name = excluded.name",
                (&profile.member, profile.name.trim()),
            )
            .map_err(|e| format!("Save member: {e}"))?;
        }
    }
    Ok(())
}

/// Writes this member's next change file. Its number follows both the local
/// count and the files present (a library restored from a snapshot never
/// overwrites a published file).
fn write_changes(conn: &Connection, folder: &Path, me: &str, stamp: &str, changes: Vec<Change>) -> Result<(), String> {
    let dir = member_dir(folder, me).join(CHANGES_DIR);
    let written: i64 = conn
        .query_row("SELECT seq FROM family_members WHERE member = ?1", [me], |row| row.get(0))
        .map_err(|e| format!("Read change number: {e}"))?;
    let written = written.max(0) as u64;
    let mut seq = change_files(&dir).last().map_or(0, |(seq, _)| *seq).max(written) + 1;
    while dir.join(format!("{seq:09}.json")).exists() {
        seq += 1;
    }
    write_json(
        &dir.join(format!("{seq:09}.json")),
        &ChangeFile { member: me.into(), seq, stamp: stamp.into(), changes },
    )?;
    conn.execute("UPDATE family_members SET seq = ?1 WHERE member = ?2", (seq as i64, me))
        .map(|_| ())
        .map_err(|e| format!("Save change number: {e}"))
}

/// Change files of a member, by number.
fn change_files(dir: &Path) -> Vec<(u64, PathBuf)> {
    let mut files: Vec<(u64, PathBuf)> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| {
                    let path = entry.path();
                    let seq = path.file_name()?.to_str()?.strip_suffix(".json")?.parse().ok()?;
                    Some((seq, path))
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

/// Publishes albums and edits of shared items made since the last exchange.
fn publish_edits(conn: &Connection, target: &Target, me: &str) -> Result<(), String> {
    let stamp = new_stamp(me);
    let tx = conn.unchecked_transaction().map_err(|e| format!("Begin publish: {e}"))?;
    let albums: Vec<(i64, Option<String>, String)> = {
        let mut stmt = tx.prepare("SELECT id, uuid, name FROM albums").map_err(|e| format!("List albums: {e}"))?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .map_err(|e| format!("List albums: {e}"))?;
        rows.collect::<Result<_, _>>().map_err(|e| format!("List albums: {e}"))?
    };
    let mut changes = Vec::new();
    let mut local_albums = Vec::new();
    for (id, uuid, name) in albums {
        let uuid = match uuid {
            Some(uuid) => uuid,
            None => {
                let uuid = db::new_uuid();
                tx.execute("UPDATE albums SET uuid = ?1 WHERE id = ?2", (&uuid, id))
                    .map_err(|e| format!("Name album: {e}"))?;
                uuid
            }
        };
        let item = format!("{ALBUM_PREFIX}{uuid}");
        let value = json!(name).to_string();
        if state(&tx, &item, "name")?.and_then(|(v, _)| v).as_deref() != Some(value.as_str()) {
            set_state(&tx, &item, "name", &value, &stamp)?;
            changes.push(Change { item: item.clone(), asset: None, fields: [("name".to_string(), json!(name))].into() });
        }
        local_albums.push(item);
    }
    // Albums deleted here.
    let gone: Vec<String> = {
        let mut stmt = tx
            .prepare(
                "SELECT s.item FROM family_state s WHERE s.field = 'name' AND s.item LIKE 'album:%'
                   AND NOT EXISTS (SELECT 1 FROM family_state d WHERE d.item = s.item AND d.field = 'deleted' AND d.value = 'true')",
            )
            .map_err(|e| format!("List shared albums: {e}"))?;
        let rows = stmt.query_map([], |row| row.get(0)).map_err(|e| format!("List shared albums: {e}"))?;
        rows.collect::<Result<Vec<String>, _>>()
            .map_err(|e| format!("List shared albums: {e}"))?
            .into_iter()
            .filter(|item| !local_albums.contains(item))
            .collect()
    };
    for item in gone {
        set_state(&tx, &item, "deleted", "true", &stamp)?;
        changes.push(Change { item, asset: None, fields: [("deleted".to_string(), json!(true))].into() });
    }

    for item in local_items(&tx, "WHERE a.owner IS NOT NULL AND a.sha256 IS NOT NULL", &[])? {
        let mut fields = Fields::new();
        for (field, value) in item.fields {
            let current = value.to_string();
            let baseline = state(&tx, &item.sha256, &field)?;
            if baseline.as_ref().and_then(|(v, _)| v.as_deref()) == Some(current.as_str())
                || (baseline.is_none() && is_empty(&value))
            {
                continue;
            }
            if field == FACES {
                // Names are merged: removing one does not remove it elsewhere.
                set_state(&tx, &item.sha256, &field, &current, "")?;
                if is_empty(&value) {
                    continue;
                }
            } else {
                set_state(&tx, &item.sha256, &field, &current, &stamp)?;
            }
            fields.insert(field, value);
        }
        if !fields.is_empty() {
            changes.push(Change { item: item.sha256, asset: None, fields });
        }
    }
    for chunk in changes.chunks(CHANGES_PER_FILE) {
        write_changes(&tx, &target.location, me, &stamp, chunk.to_vec())?;
    }
    tx.commit().map_err(|e| format!("Commit publish: {e}"))
}

/// Shares the items of this library not shared yet, once backed up to the
/// family folder: thumbnails and preview are copied there, then announced.
fn publish_new_items(
    conn: &Connection,
    root: &Path,
    target: &Target,
    me: &str,
    progress: &mut Progress<impl FnMut(&SyncStatus)>,
) -> Result<u64, String> {
    const WAITING: &str = "WHERE a.owner IS NULL AND a.deleted_at IS NULL AND a.hidden = 0 AND a.sha256 IS NOT NULL
           AND EXISTS (SELECT 1 FROM asset_copies c WHERE c.asset_id = a.id AND c.target_id = ?1 AND c.verified_at IS NOT NULL)";
    let total: u64 = conn
        .query_row(&format!("SELECT COUNT(*) FROM assets a {WAITING}"), [target.id], |row| row.get(0))
        .map_err(|e| format!("Count items to share: {e}"))?;
    if total == 0 {
        return Ok(0);
    }
    progress.phase("share", Some(&target.name), total);
    let mut shared = 0;
    let mut after = 0i64;
    loop {
        let items = local_items(
            conn,
            &format!("{WAITING} AND a.id > ?2 ORDER BY a.id LIMIT {CHANGES_PER_FILE}"),
            &[&target.id, &after],
        )?;
        let Some(last) = items.last() else {
            break;
        };
        after = last.asset_id;
        // Files first, outside the transaction.
        let mut ready = Vec::new();
        for item in items {
            let asset = shared_asset(conn, item.asset_id, target.id)?;
            progress.step(&asset.file_name);
            let mut copied = true;
            for (variant, key) in [
                ("small_thumb", storage::small_thumb_key(&item.sha256)?),
                ("medium_thumb", storage::medium_thumb_key(&item.sha256)?),
                ("preview", storage::preview_key(&item.sha256)?),
            ] {
                if let Some(local) = variant_path(conn, root, item.asset_id, variant)? {
                    copied &= copy_missing(&local, &storage::resolve(&target.location, &key)).is_ok();
                }
            }
            if copied {
                ready.push((item, asset));
            }
        }
        if ready.is_empty() {
            continue;
        }
        let stamp = new_stamp(me);
        let tx = conn.unchecked_transaction().map_err(|e| format!("Begin share: {e}"))?;
        let mut changes = Vec::new();
        for (item, asset) in ready {
            let mut fields = Fields::new();
            for (field, value) in item.fields {
                // Empty fields carry no stamp: any member's value wins.
                let empty = is_empty(&value);
                let field_stamp = if empty || field == FACES { "" } else { stamp.as_str() };
                set_state(&tx, &item.sha256, &field, &value.to_string(), field_stamp)?;
                if !empty {
                    fields.insert(field, value);
                }
            }
            set_state(&tx, &item.sha256, OBJECT, &asset.original, "")?;
            tx.execute("UPDATE assets SET owner = ?1 WHERE id = ?2", (me, item.asset_id))
                .map_err(|e| format!("Mark shared: {e}"))?;
            changes.push(Change { item: item.sha256, asset: Some(asset), fields });
        }
        shared += changes.len() as u64;
        write_changes(&tx, &target.location, me, &stamp, changes)?;
        tx.commit().map_err(|e| format!("Commit share: {e}"))?;
    }
    Ok(shared)
}

fn variant_path(conn: &Connection, root: &Path, asset_id: i64, variant: &str) -> Result<Option<PathBuf>, String> {
    let key: Option<String> = conn
        .prepare_cached("SELECT rel_path FROM asset_variants WHERE asset_id = ?1 AND variant_type = ?2")
        .and_then(|mut stmt| stmt.query_row((asset_id, variant), |row| row.get(0)).optional())
        .map_err(|e| format!("Read {variant}: {e}"))?;
    Ok(key.map(|key| storage::resolve(root, &key)).filter(|path| path.is_file()))
}

fn shared_asset(conn: &Connection, asset_id: i64, target_id: i64) -> Result<SharedAsset, String> {
    conn.query_row(
        "SELECT c.object_key, COALESCE(a.media_type, 'image'), a.format, a.file_name, a.width, a.height,
                a.duration, COALESCE(a.file_size, 0), a.camera_make, a.camera_model, a.lens_model, a.f_number,
                a.exposure_time, a.iso, a.focal_length, COALESCE(a.imported_at, ''), a.rotation
         FROM assets a JOIN asset_copies c ON c.asset_id = a.id AND c.target_id = ?2
         WHERE a.id = ?1",
        (asset_id, target_id),
        |row| {
            Ok(SharedAsset {
                original: row.get(0)?,
                media_type: row.get(1)?,
                format: row.get(2)?,
                file_name: row.get(3)?,
                width: row.get(4)?,
                height: row.get(5)?,
                duration: row.get(6)?,
                file_size: row.get(7)?,
                camera_make: row.get(8)?,
                camera_model: row.get(9)?,
                lens_model: row.get(10)?,
                f_number: row.get(11)?,
                exposure_time: row.get(12)?,
                iso: row.get(13)?,
                focal_length: row.get(14)?,
                imported_at: row.get(15)?,
                rotation: row.get(16)?,
            })
        },
    )
    .map_err(|e| format!("Read item to share: {e}"))
}

/// Applies the change files of the other members not applied yet. Returns
/// the number of items received.
fn receive(
    conn: &Connection,
    root: &Path,
    target: &Target,
    me: &str,
    progress: &mut Progress<impl FnMut(&SyncStatus)>,
    report: &mut SyncReport,
) -> Result<u64, String> {
    let mut pending = Vec::new();
    let Ok(entries) = fs::read_dir(target.location.join(MEMBERS_DIR)) else {
        return Ok(0);
    };
    for entry in entries.flatten() {
        let Some(member) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if member == me {
            continue;
        }
        let applied: i64 = conn
            .query_row("SELECT seq FROM family_members WHERE member = ?1", [&member], |row| row.get(0))
            .optional()
            .map_err(|e| format!("Read member: {e}"))?
            .unwrap_or(0);
        for (seq, path) in change_files(&entry.path().join(CHANGES_DIR)) {
            if seq > applied as u64 {
                pending.push((member.clone(), path));
            }
        }
    }
    if pending.is_empty() {
        return Ok(0);
    }
    progress.phase("receive", Some(&target.name), pending.len() as u64);
    let mut received = 0;
    let mut failed: Vec<String> = Vec::new();
    for (member, path) in pending {
        if failed.contains(&member) {
            continue; // Files of a member are applied in order.
        }
        progress.step(&member);
        let result = read_json::<ChangeFile>(&path)
            .filter(|file| file.member == member)
            .ok_or_else(|| format!("Unreadable change file {}", path.display()))
            .and_then(|file| apply_file(conn, root, target, &file));
        match result {
            Ok(count) => received += count,
            Err(err) => {
                report.errors.push(err);
                failed.push(member);
            }
        }
    }
    Ok(received)
}

fn apply_file(conn: &Connection, root: &Path, target: &Target, file: &ChangeFile) -> Result<u64, String> {
    // Thumbnails of new items first, outside the transaction.
    for change in file.changes.iter().filter(|change| change.asset.is_some()) {
        if storage::small_thumb_key(&change.item).is_err() || assets::find_by_sha(conn, &change.item)?.is_some() {
            continue;
        }
        for key in [storage::small_thumb_key(&change.item)?, storage::medium_thumb_key(&change.item)?] {
            copy_missing(&storage::resolve(&target.location, &key), &storage::resolve_for_write(root, &key)?)?;
        }
    }
    let tx = conn.unchecked_transaction().map_err(|e| format!("Begin receive: {e}"))?;
    tx.execute(
        "INSERT INTO family_members (member, name) VALUES (?1, ?1) ON CONFLICT(member) DO NOTHING",
        [&file.member],
    )
    .map_err(|e| format!("Add member: {e}"))?;
    let mut received = 0;
    // Albums before the items placed in them.
    let (albums, items): (Vec<&Change>, Vec<&Change>) =
        file.changes.iter().partition(|change| change.item.starts_with(ALBUM_PREFIX));
    for change in albums {
        apply_album(&tx, change, &file.stamp)?;
    }
    for change in items {
        if storage::small_thumb_key(&change.item).is_err() {
            continue; // Not a SHA-256.
        }
        received += apply_change(&tx, root, target, &file.member, &file.stamp, change)? as u64;
    }
    tx.execute("UPDATE family_members SET seq = ?1 WHERE member = ?2", (file.seq as i64, &file.member))
        .map_err(|e| format!("Save change number: {e}"))?;
    tx.commit().map_err(|e| format!("Commit receive: {e}"))?;
    Ok(received)
}

fn apply_album(conn: &Connection, change: &Change, stamp: &str) -> Result<(), String> {
    let uuid = &change.item[ALBUM_PREFIX.len()..];
    for (field, value) in &change.fields {
        if !["name", "deleted"].contains(&field.as_str())
            || state(conn, &change.item, field)?.is_some_and(|(_, current)| stamp <= current.as_str())
        {
            continue;
        }
        let album: Option<i64> = conn
            .query_row("SELECT id FROM albums WHERE uuid = ?1", [uuid], |row| row.get(0))
            .optional()
            .map_err(|e| format!("Find album: {e}"))?;
        let deleted = state(conn, &change.item, "deleted")?.and_then(|(v, _)| v).as_deref() == Some("true");
        match (field.as_str(), album) {
            ("name", Some(id)) => {
                conn.execute("UPDATE albums SET name = ?1 WHERE id = ?2", (value.as_str().unwrap_or_default(), id))
                    .map_err(|e| format!("Rename album: {e}"))?;
            }
            ("name", None) if !deleted => {
                conn.execute(
                    "INSERT INTO albums (name, created_at, uuid) VALUES (?1, ?2, ?3)",
                    (value.as_str().unwrap_or_default(), Local::now().to_rfc3339(), uuid),
                )
                .map_err(|e| format!("Add album: {e}"))?;
            }
            ("deleted", Some(id)) if value == &json!(true) => {
                conn.execute("DELETE FROM album_assets WHERE album_id = ?1", [id])
                    .and_then(|_| conn.execute("DELETE FROM albums WHERE id = ?1", [id]))
                    .map_err(|e| format!("Delete album: {e}"))?;
            }
            _ => {}
        }
        set_state(conn, &change.item, field, &value.to_string(), stamp)?;
    }
    Ok(())
}

/// Applies a change to an item. Returns whether the item was new here.
fn apply_change(conn: &Connection, root: &Path, target: &Target, member: &str, stamp: &str, change: &Change) -> Result<bool, String> {
    let sha256 = &change.item;
    let mut asset_id = assets::find_by_sha(conn, sha256)?;
    let mut new = false;
    if let Some(asset) = &change.asset {
        match asset_id {
            None => {
                let id = insert_shared(conn, root, target, member, sha256, asset)?;
                asset_id = Some(id);
                new = true;
                // Values received before the item itself.
                for field in FIELDS {
                    if let Some((Some(value), _)) = state(conn, sha256, field)? {
                        let value: Value = serde_json::from_str(&value).unwrap_or(Value::Null);
                        apply_field(conn, root, target, id, field, &value)?;
                    }
                }
            }
            Some(id) => {
                // The same photo was also in this library.
                let unshared = conn
                    .execute("UPDATE assets SET owner = ?1 WHERE id = ?2 AND owner IS NULL", (member, id))
                    .map_err(|e| format!("Mark shared: {e}"))?
                    > 0;
                if unshared {
                    let local = local_items(conn, "WHERE a.id = ?1", &[&id])?;
                    for (field, value) in local.into_iter().flat_map(|item| item.fields) {
                        if state(conn, sha256, &field)?.is_none() {
                            set_state(conn, sha256, &field, &value.to_string(), "")?;
                        }
                    }
                }
            }
        }
        set_state(conn, sha256, OBJECT, &asset.original, "")?;
    }
    let mut applied = Vec::new();
    for (field, value) in &change.fields {
        if field == FACES {
            merge_face_names(conn, sha256, value)?;
            continue;
        }
        if !FIELDS.contains(&field.as_str()) || state(conn, sha256, field)?.is_some_and(|(_, current)| stamp <= current.as_str()) {
            continue;
        }
        match asset_id {
            Some(id) => {
                apply_field(conn, root, target, id, field, value)?;
                applied.push(field.as_str());
            }
            None => set_state(conn, sha256, field, &value.to_string(), stamp)?,
        }
    }
    if let (Some(id), false) = (asset_id, applied.is_empty()) {
        // What the library holds now, which may differ (an unknown album).
        let local = local_items(conn, "WHERE a.id = ?1", &[&id])?;
        for (field, value) in local.into_iter().flat_map(|item| item.fields) {
            if applied.contains(&field.as_str()) {
                set_state(conn, sha256, &field, &value.to_string(), stamp)?;
            }
        }
    }
    Ok(new)
}

/// Adds an item shared by another member: its original stays in the family
/// folder (offloaded), its thumbnails were copied.
fn insert_shared(conn: &Connection, root: &Path, target: &Target, member: &str, sha256: &str, asset: &SharedAsset) -> Result<i64, String> {
    let ext = Path::new(&asset.original).extension().and_then(|e| e.to_str()).unwrap_or("bin");
    let small = storage::small_thumb_key(sha256)?;
    let medium = storage::medium_thumb_key(sha256)?;
    let has_thumbs = storage::resolve(root, &small).is_file() && storage::resolve(root, &medium).is_file();
    let id = assets::insert_in(
        conn,
        &NewAsset {
            sha256: sha256.into(),
            media_type: asset.media_type.clone(),
            format: asset.format.clone(),
            original_key: storage::original_key(sha256, ext)?,
            file_name: asset.file_name.clone(),
            width: asset.width,
            height: asset.height,
            duration: asset.duration,
            file_size: asset.file_size,
            capture: CaptureInfo {
                captured_at: None,
                camera_make: asset.camera_make.clone(),
                camera_model: asset.camera_model.clone(),
                lens_model: asset.lens_model.clone(),
                f_number: asset.f_number,
                exposure_time: asset.exposure_time,
                iso: asset.iso,
                focal_length: asset.focal_length,
            },
            imported_at: if asset.imported_at.is_empty() { Local::now().to_rfc3339() } else { asset.imported_at.clone() },
            import_id: None,
            thumb_keys: has_thumbs.then_some((small, medium)),
            preview_key: None,
            location: None,
            location_scanned: true,
        },
    )?;
    conn.execute(
        "UPDATE assets SET offloaded = 1, offload_requested = 1, owner = ?1, rotation = ?2,
                thumb_failed_at = CASE WHEN ?3 THEN NULL ELSE ?4 END
         WHERE id = ?5",
        (member, asset.rotation.rem_euclid(4), has_thumbs, Local::now().to_rfc3339(), id),
    )
    .and_then(|_| {
        conn.execute(
            "INSERT OR REPLACE INTO asset_copies (asset_id, target_id, object_key, size, verified_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            (id, target.id, &asset.original, asset.file_size, Local::now().to_rfc3339()),
        )
    })
    .map_err(|e| format!("Record shared item: {e}"))?;
    Ok(id)
}

fn apply_field(conn: &Connection, root: &Path, target: &Target, asset_id: i64, field: &str, value: &Value) -> Result<(), String> {
    let text = value.as_str();
    let strings = || -> Vec<String> {
        value.as_array().map(|items| items.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default()
    };
    let update = |sql: &str| {
        conn.execute(sql, (text, asset_id))
            .map_err(|e| format!("Apply {field}: {e}"))
            .and_then(|_| crate::fts::reindex(conn, asset_id))
    };
    match field {
        "title" => update("UPDATE assets SET title = ?1 WHERE id = ?2"),
        "caption" => update("UPDATE assets SET caption = ?1 WHERE id = ?2"),
        "date" => update("UPDATE assets SET captured_at = ?1 WHERE id = ?2"),
        "location" => {
            let location = value.as_array().and_then(|pair| Some((pair.first()?.as_f64()?, pair.get(1)?.as_f64()?)));
            places::set_location(conn, asset_id, location)
        }
        "keywords" => assets::set_keywords(conn, asset_id, &strings()),
        "rotation" => {
            let current: i64 = conn
                .query_row("SELECT rotation FROM assets WHERE id = ?1", [asset_id], |row| row.get(0))
                .map_err(|e| format!("Read rotation: {e}"))?;
            let quarters = (value.as_i64().unwrap_or(0) - current).rem_euclid(4);
            if quarters == 0 {
                return Ok(());
            }
            thumbnails::rotate_in(conn, root, asset_id, quarters)
        }
        "albums" => {
            let uuids = serde_json::to_string(&strings()).map_err(|e| format!("Albums: {e}"))?;
            conn.execute(
                "DELETE FROM album_assets WHERE asset_id = ?1
                   AND album_id IN (SELECT id FROM albums WHERE uuid NOT IN (SELECT value FROM json_each(?2)))",
                (asset_id, &uuids),
            )
            .and_then(|_| {
                conn.execute(
                    "INSERT OR IGNORE INTO album_assets (album_id, asset_id)
                     SELECT id, ?1 FROM albums WHERE uuid IN (SELECT value FROM json_each(?2))",
                    (asset_id, &uuids),
                )
            })
            .map(|_| ())
            .map_err(|e| format!("Apply albums: {e}"))
        }
        "deleted" => {
            if value == &json!(true) {
                conn.execute(
                    "UPDATE assets SET deleted_at = COALESCE(deleted_at, ?1) WHERE id = ?2",
                    (Local::now().to_rfc3339(), asset_id),
                )
                .map(|_| ())
                .map_err(|e| format!("Apply deletion: {e}"))
            } else {
                conn.execute("UPDATE assets SET deleted_at = NULL WHERE id = ?1", [asset_id])
                    .map_err(|e| format!("Apply restore: {e}"))?;
                // Restored after its files left the family folder: back it up again.
                let key: Option<String> = conn
                    .query_row(
                        "SELECT object_key FROM asset_copies WHERE asset_id = ?1 AND target_id = ?2",
                        (asset_id, target.id),
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(|e| format!("Read copy: {e}"))?;
                if key.is_some_and(|key| !targets::object_path(target, &key).is_file()) {
                    conn.execute("DELETE FROM asset_copies WHERE asset_id = ?1 AND target_id = ?2", (asset_id, target.id))
                        .map_err(|e| format!("Forget copy: {e}"))?;
                }
                Ok(())
            }
        }
        _ => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// Face names
// ---------------------------------------------------------------------------

type FaceBox = (f64, f64, f64, f64);

fn overlap(a: FaceBox, b: FaceBox) -> f64 {
    let width = (a.0 + a.2).min(b.0 + b.2) - a.0.max(b.0);
    let height = (a.1 + a.3).min(b.1 + b.3) - a.1.max(b.1);
    if width <= 0.0 || height <= 0.0 {
        return 0.0;
    }
    let intersection = width * height;
    intersection / (a.2 * a.3 + b.2 * b.3 - intersection)
}

/// Records names received for faces of an item (`[[x, y, width, height,
/// name]…]`); a name given to the same face replaces the earlier one.
fn merge_face_names(conn: &Connection, item: &str, value: &Value) -> Result<(), String> {
    let known: Vec<(i64, FaceBox, String)> = {
        let mut stmt = conn
            .prepare_cached("SELECT id, x, y, width, height, name FROM family_face_names WHERE item = ?1")
            .map_err(|e| format!("Read face names: {e}"))?;
        let rows = stmt
            .query_map([item], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?), row.get(5)?)))
            .map_err(|e| format!("Read face names: {e}"))?;
        rows.collect::<Result<_, _>>().map_err(|e| format!("Read face names: {e}"))?
    };
    for entry in value.as_array().into_iter().flatten() {
        let Some(parts) = entry.as_array().filter(|parts| parts.len() == 5) else {
            continue;
        };
        let numbers: Vec<f64> = parts[..4].iter().filter_map(Value::as_f64).collect();
        let (Some(name), Ok([x, y, width, height])) = (parts[4].as_str().map(str::trim).filter(|n| !n.is_empty()), <[f64; 4]>::try_from(numbers)) else {
            continue;
        };
        let face = (x, y, width, height);
        match known.iter().find(|(_, other, _)| overlap(face, *other) >= 0.5) {
            Some((_, _, known_name)) if known_name == name => {}
            Some((id, _, _)) => {
                conn.execute("UPDATE family_face_names SET name = ?1 WHERE id = ?2", (name, id))
                    .map_err(|e| format!("Save face name: {e}"))?;
            }
            None => {
                conn.execute(
                    "INSERT INTO family_face_names (item, x, y, width, height, name) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    (item, x, y, width, height, name),
                )
                .map_err(|e| format!("Save face name: {e}"))?;
            }
        }
    }
    Ok(())
}

/// Names the people of this library from the names received, where faces
/// match. A name given on this computer always wins.
pub fn apply_face_names(conn: &Connection) -> Result<(), String> {
    let received: Vec<(i64, FaceBox, String)> = {
        let mut stmt = conn
            .prepare(
                "SELECT a.id, n.x, n.y, n.width, n.height, n.name FROM family_face_names n
                 JOIN assets a ON a.sha256 = n.item
                 WHERE EXISTS (SELECT 1 FROM faces f WHERE f.asset_id = a.id)",
            )
            .map_err(|e| format!("Read face names: {e}"))?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?), row.get(5)?)))
            .map_err(|e| format!("Read face names: {e}"))?;
        rows.collect::<Result<_, _>>().map_err(|e| format!("Read face names: {e}"))?
    };
    if received.is_empty() {
        return Ok(());
    }
    let tx = conn.unchecked_transaction().map_err(|e| format!("Begin face names: {e}"))?;
    for (asset_id, face_box, name) in received {
        let local: Vec<(i64, FaceBox, Option<i64>, Option<String>)> = {
            let mut stmt = tx
                .prepare_cached(
                    "SELECT f.id, f.x, f.y, f.width, f.height, f.person_id, p.name
                     FROM faces f LEFT JOIN people p ON p.id = f.person_id WHERE f.asset_id = ?1",
                )
                .map_err(|e| format!("Read faces: {e}"))?;
            let rows = stmt
                .query_map([asset_id], |row| {
                    Ok((row.get(0)?, (row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?), row.get(5)?, row.get(6)?))
                })
                .map_err(|e| format!("Read faces: {e}"))?;
            rows.collect::<Result<_, _>>().map_err(|e| format!("Read faces: {e}"))?
        };
        let best = local
            .into_iter()
            .map(|(id, other, person, person_name)| (overlap(face_box, other), id, person, person_name))
            .filter(|(score, ..)| *score >= FACE_MATCH)
            .max_by(|a, b| a.0.total_cmp(&b.0));
        let Some((_, face_id, person, None)) = best else {
            continue;
        };
        let named = faces::find_by_name(&tx, &name, None)?;
        let rejected = match named {
            Some(named) => tx
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM face_rejections WHERE face_id = ?1 AND person_id = ?2)",
                    (face_id, named),
                    |row| row.get::<_, bool>(0),
                )
                .map_err(|e| format!("Read rejections: {e}"))?,
            None => false,
        };
        if rejected {
            continue;
        }
        match (person, named) {
            (Some(person), Some(named)) => faces::merge_people_in(&tx, &[person], named)?,
            (Some(person), None) => faces::rename_person(&tx, person, &name)?,
            (None, _) => {
                faces::name_face_in(&tx, face_id, &name)?;
            }
        }
    }
    tx.commit().map_err(|e| format!("Commit face names: {e}"))
}

// ---------------------------------------------------------------------------
// Family bin
// ---------------------------------------------------------------------------

/// Removes from the family folder the files of items this member deleted
/// before `cutoff` (a stamp) and that left this library since (purged from
/// Recently Deleted), unless someone restored them.
fn clean_bin(conn: &Connection, target: &Target, me: &str, cutoff: &str) -> Result<u64, String> {
    let items: Vec<(String, String)> = {
        let mut stmt = conn
            .prepare(
                "SELECT d.item, o.value FROM family_state d
                 JOIN family_state o ON o.item = d.item AND o.field = ?3
                 WHERE d.field = 'deleted' AND d.value = 'true' AND d.stamp < ?1
                   AND substr(d.stamp, instr(d.stamp, '|') + 1) = ?2
                   AND NOT EXISTS (SELECT 1 FROM assets a WHERE a.sha256 = d.item)
                   AND NOT EXISTS (SELECT 1 FROM family_state p WHERE p.item = d.item AND p.field = ?4)",
            )
            .map_err(|e| format!("List deleted items: {e}"))?;
        let rows = stmt
            .query_map((cutoff, me, OBJECT, PURGED), |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|e| format!("List deleted items: {e}"))?;
        rows.collect::<Result<_, _>>().map_err(|e| format!("List deleted items: {e}"))?
    };
    for (item, original) in &items {
        for key in [
            Some(original.clone()),
            storage::small_thumb_key(item).ok(),
            storage::medium_thumb_key(item).ok(),
            storage::preview_key(item).ok(),
        ]
        .into_iter()
        .flatten()
        {
            match fs::remove_file(storage::resolve(&target.location, &key)) {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("Remove {key} from the family folder: {err}"))
                }
                _ => {}
            }
        }
        set_state(conn, item, PURGED, "true", "")?;
    }
    Ok(items.len() as u64)
}

#[cfg(test)]
mod tests;
