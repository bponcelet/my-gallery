//! Events: photos taken close together in time (and place), found
//! automatically. Their titles are composed in the app language from the
//! event's kind (content search), place and people; a user title wins.
//!
//! Events are rebuilt when the library changes. New segments take over the
//! event they mostly overlap, so user titles survive rebuilds.

pub mod trips;

use chrono::{DateTime, Local, NaiveDateTime};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{Arc, Mutex},
};

use crate::{
    config::Settings,
    places,
    semantic::{self, encoders::{dot, from_blob, normalize, EMBEDDING_DIM}},
    storage,
};

/// More than this without photos starts a new event…
const SPLIT_GAP_SECS: i64 = 3 * 3600;
/// …or more than this when the next photo is far away.
const PLACE_SPLIT_GAP_SECS: i64 = 3600;
const PLACE_SPLIT_KM: f64 = 30.0;
/// Smaller groups are not events.
const MIN_EVENT_ITEMS: usize = 5;
/// Increase to rebuild every library's events after a rule change.
const ALGORITHM_VERSION: i64 = 1;
/// A kind is kept when it scores this much above the average kind.
const KIND_MARGIN: f32 = 0.04;

/// Event kinds (id, CLIP prompt). Labels are translated by the UI.
pub const KINDS: &[(&str, &str)] = &[
    ("birthday", "a birthday party with a cake and candles"),
    ("wedding", "a wedding ceremony with the bride and groom"),
    ("party", "friends at a party"),
    ("christmas", "christmas with a christmas tree and presents"),
    ("concert", "a concert with musicians on stage"),
    ("sports", "people playing a sports game"),
    ("beach", "a day at the beach with sand and sea"),
    ("pool", "people swimming in a swimming pool"),
    ("snorkeling", "snorkeling underwater among fish"),
    ("hiking", "hiking on a mountain trail"),
    ("snow", "skiing in the snow"),
    ("city", "a walk in the streets of a city"),
    ("museum", "visiting a museum"),
    ("restaurant", "a meal at a restaurant"),
    ("picnic", "a picnic in a park"),
    ("camping", "camping with a tent"),
    ("boat", "a boat trip at sea"),
    ("waterfall", "a waterfall in the jungle"),
    ("wildlife", "wild animals in nature"),
    ("garden", "flowers in a garden"),
    ("temple", "visiting a temple"),
    ("playground", "children playing at a playground"),
    ("road_trip", "a road trip by car"),
    ("sunset", "a sunset over the sea"),
];

#[derive(Debug, Clone)]
pub struct Item {
    pub asset_id: i64,
    pub time: i64,
    pub captured_at: String,
    pub location: Option<(f64, f64)>,
    pub place_id: Option<i64>,
}

/// Seconds since the epoch; dates without an offset are read as UTC
/// (only the gaps between photos matter).
pub fn parse_time(text: &str) -> Option<i64> {
    if let Ok(time) = DateTime::parse_from_rfc3339(text) {
        return Some(time.timestamp());
    }
    NaiveDateTime::parse_from_str(text.get(..19)?, "%Y-%m-%dT%H:%M:%S")
        .ok()
        .map(|time| time.and_utc().timestamp())
}

fn far_apart(a: &Item, b: &Item) -> bool {
    match (a.location, b.location) {
        (Some(a), Some(b)) => places::haversine_km(a.0, a.1, b.0, b.1) > PLACE_SPLIT_KM,
        _ => false,
    }
}

/// Splits time-sorted items into events (groups of item indexes).
pub fn segment(items: &[Item]) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let starts_new = match index.checked_sub(1).map(|previous| &items[previous]) {
            None => true,
            Some(previous) => {
                let gap = item.time - previous.time;
                gap > SPLIT_GAP_SECS || (gap > PLACE_SPLIT_GAP_SECS && far_apart(previous, item))
            }
        };
        if starts_new {
            groups.push(Vec::new());
        }
        groups.last_mut().expect("pushed above").push(index);
    }
    groups.into_iter().filter(|group| group.len() >= MIN_EVENT_ITEMS).collect()
}

/// The kind whose prompt best matches the event's average image, if it
/// stands out from the other kinds.
pub fn classify(mean: &[f32], kinds: &[(&'static str, Vec<f32>)]) -> Option<&'static str> {
    if kinds.is_empty() {
        return None;
    }
    let scores: Vec<f32> = kinds.iter().map(|(_, embedding)| dot(mean, embedding)).collect();
    let average = scores.iter().sum::<f32>() / scores.len() as f32;
    let (best, score) = scores.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?;
    (score - average >= KIND_MARGIN).then_some(kinds[best].0)
}

/// Kind ids with the embedding of their prompt.
type KindEmbeddings = Vec<(&'static str, Vec<f32>)>;

static KIND_EMBEDDINGS: Mutex<Option<Arc<KindEmbeddings>>> = Mutex::new(None);

fn kind_embeddings(models_dir: &Path) -> Result<Arc<KindEmbeddings>, String> {
    let mut cached = KIND_EMBEDDINGS.lock().unwrap_or_else(|e| e.into_inner());
    if cached.is_none() {
        let mut kinds = Vec::new();
        for (id, prompt) in KINDS {
            kinds.push((*id, semantic::embed_text(models_dir, &format!("a photo of {prompt}"))?));
        }
        *cached = Some(Arc::new(kinds));
    }
    Ok(cached.clone().expect("computed above"))
}

/// Releases the kind embeddings (with the text model).
pub fn unload() {
    *KIND_EMBEDDINGS.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn mean_of(vectors: &[&Vec<f32>]) -> Option<Vec<f32>> {
    if vectors.is_empty() {
        return None;
    }
    let mut sum = vec![0f32; EMBEDDING_DIM];
    for vector in vectors {
        sum.iter_mut().zip(vector.iter()).for_each(|(s, v)| *s += v);
    }
    normalize(&mut sum);
    Some(sum)
}

// ---------------------------------------------------------------------------
// Rebuild
// ---------------------------------------------------------------------------

const VISIBLE: &str = "a.deleted_at IS NULL AND a.hidden = 0";

/// Changes whenever something events depend on changes.
fn signature(conn: &Connection, with_kinds: bool) -> Result<String, String> {
    conn.query_row(
        &format!(
            "SELECT COUNT(*), TOTAL(a.id), TOTAL(julianday(substr(COALESCE(a.captured_at, a.imported_at), 1, 19))),
                    TOTAL(COALESCE(a.place_id, 0)), (SELECT COUNT(*) FROM asset_embeddings)
             FROM assets a WHERE {VISIBLE}"
        ),
        [],
        |row| {
            Ok(format!(
                "v{ALGORITHM_VERSION}:{}:{}:{:.6}:{}:{}:{with_kinds}",
                row.get::<_, i64>(0)?,
                row.get::<_, f64>(1)?,
                row.get::<_, f64>(2)?,
                row.get::<_, f64>(3)?,
                row.get::<_, i64>(4)?,
            ))
        },
    )
    .map_err(|e| format!("Read events state: {e}"))
}

fn load_items(conn: &Connection) -> Result<Vec<Item>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT a.id, COALESCE(a.captured_at, a.imported_at), a.latitude, a.longitude, a.place_id
             FROM assets a WHERE {VISIBLE}"
        ))
        .map_err(|e| format!("Read items: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<f64>>(2)?,
                row.get::<_, Option<f64>>(3)?,
                row.get::<_, Option<i64>>(4)?,
            ))
        })
        .map_err(|e| format!("Read items: {e}"))?;
    let mut items = Vec::new();
    for row in rows {
        let (asset_id, captured_at, latitude, longitude, place_id) = row.map_err(|e| format!("Read items: {e}"))?;
        let Some(captured_at) = captured_at else { continue };
        let Some(time) = parse_time(&captured_at) else { continue };
        items.push(Item { asset_id, time, captured_at, location: latitude.zip(longitude), place_id });
    }
    items.sort_by_key(|item| (item.time, item.asset_id));
    Ok(items)
}

fn load_embeddings(conn: &Connection) -> Result<HashMap<i64, Vec<f32>>, String> {
    let mut stmt = conn
        .prepare("SELECT asset_id, vector FROM asset_embeddings WHERE model = ?1")
        .map_err(|e| format!("Read embeddings: {e}"))?;
    let rows = stmt
        .query_map([semantic::EMBEDDING_MODEL], |row| Ok((row.get::<_, i64>(0)?, from_blob(&row.get::<_, Vec<u8>>(1)?))))
        .map_err(|e| format!("Read embeddings: {e}"))?;
    rows.collect::<Result<_, _>>().map_err(|e| format!("Read embeddings: {e}"))
}

/// What a rebuild decided for one event.
struct Built {
    asset_ids: Vec<i64>,
    start_at: String,
    end_at: String,
    place_id: Option<i64>,
    kind: Option<&'static str>,
    cover: i64,
}

fn build(group: &[usize], items: &[Item], embeddings: &HashMap<i64, Vec<f32>>, kinds: &[(&'static str, Vec<f32>)]) -> Built {
    let members: Vec<&Item> = group.iter().map(|&i| &items[i]).collect();
    let mut place_counts: HashMap<i64, usize> = HashMap::new();
    for place in members.iter().filter_map(|item| item.place_id) {
        *place_counts.entry(place).or_default() += 1;
    }
    let place_id = place_counts.into_iter().max_by_key(|&(place, count)| (count, -place)).map(|(place, _)| place);
    let vectors: Vec<&Vec<f32>> = members.iter().filter_map(|item| embeddings.get(&item.asset_id)).collect();
    let mean = mean_of(&vectors);
    // Cover: the most typical photo of the event, else the middle one.
    let cover = match &mean {
        Some(mean) => members
            .iter()
            .filter_map(|item| embeddings.get(&item.asset_id).map(|e| (item.asset_id, dot(mean, e))))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id),
        None => None,
    }
    .unwrap_or(members[members.len() / 2].asset_id);
    Built {
        asset_ids: members.iter().map(|item| item.asset_id).collect(),
        start_at: members[0].captured_at.clone(),
        end_at: members[members.len() - 1].captured_at.clone(),
        place_id,
        kind: mean.as_ref().and_then(|mean| classify(mean, kinds)),
        cover,
    }
}

/// Rebuilds the events (and trips) if the library changed. Returns whether
/// it did. Events edited by the user (`manual`) keep their photos; the
/// other photos, minus those removed from events, are segmented again.
pub fn refresh(conn: &mut Connection, models_dir: &Path, settings: &Settings) -> Result<bool, String> {
    let with_kinds = semantic::ready(settings, models_dir);
    let current = signature(conn, with_kinds)?;
    let previous: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key = 'events_signature'", [], |row| row.get(0))
        .optional()
        .map_err(|e| format!("Read events state: {e}"))?;
    if previous.as_deref() == Some(current.as_str()) {
        return Ok(false);
    }

    let items = load_items(conn)?;
    let (embeddings, kinds) = if with_kinds {
        (load_embeddings(conn)?, kind_embeddings(models_dir)?.as_ref().clone())
    } else {
        (HashMap::new(), Vec::new())
    };
    let manual = manual_members(conn)?;
    let excluded: HashSet<i64> = query_ids(conn, "SELECT asset_id FROM event_exclusions")?;
    let taken: HashSet<i64> = manual.values().flatten().copied().collect();

    // Manual events: their photos still visible, in time order.
    let index: HashMap<i64, usize> = items.iter().enumerate().map(|(i, item)| (item.asset_id, i)).collect();
    let mut manual_built = Vec::new();
    for (&event_id, members) in &manual {
        let mut group: Vec<usize> = members.iter().filter_map(|id| index.get(id).copied()).collect();
        group.sort_unstable();
        manual_built.push((event_id, (!group.is_empty()).then(|| build(&group, &items, &embeddings, &kinds))));
    }
    // Automatic events from the remaining photos.
    let free: Vec<Item> = items
        .iter()
        .filter(|item| !taken.contains(&item.asset_id) && !excluded.contains(&item.asset_id))
        .cloned()
        .collect();
    let automatic: Vec<Built> = segment(&free).iter().map(|group| build(group, &free, &embeddings, &kinds)).collect();
    store(conn, &automatic, &manual_built)?;
    trips::rebuild(conn)?;
    conn.execute(
        "INSERT INTO meta (key, value) VALUES ('events_signature', ?1)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [&current],
    )
    .map_err(|e| format!("Save events state: {e}"))?;
    Ok(true)
}

fn query_ids(conn: &Connection, sql: &str) -> Result<HashSet<i64>, String> {
    let mut stmt = conn.prepare(sql).map_err(|e| format!("Read events: {e}"))?;
    let rows = stmt.query_map([], |row| row.get(0)).map_err(|e| format!("Read events: {e}"))?;
    rows.collect::<Result<_, _>>().map_err(|e| format!("Read events: {e}"))
}

/// Photos of each manual event.
fn manual_members(conn: &Connection) -> Result<HashMap<i64, Vec<i64>>, String> {
    let mut members: HashMap<i64, Vec<i64>> = HashMap::new();
    for event_id in query_ids(conn, "SELECT id FROM events WHERE manual = 1")? {
        members.insert(event_id, Vec::new());
    }
    let mut stmt = conn
        .prepare("SELECT ea.event_id, ea.asset_id FROM event_assets ea JOIN events e ON e.id = ea.event_id WHERE e.manual = 1")
        .map_err(|e| format!("Read events: {e}"))?;
    let rows = stmt
        .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))
        .map_err(|e| format!("Read events: {e}"))?;
    for row in rows {
        let (event_id, asset_id) = row.map_err(|e| format!("Read events: {e}"))?;
        members.entry(event_id).or_default().push(asset_id);
    }
    Ok(members)
}

fn update_event(conn: &Connection, event_id: i64, event: &Built) -> Result<(), String> {
    conn.execute(
        "UPDATE events SET kind = ?1, place_id = ?2, start_at = ?3, end_at = ?4, cover_asset_id = ?5, asset_count = ?6
         WHERE id = ?7",
        (event.kind, event.place_id, &event.start_at, &event.end_at, event.cover, event.asset_ids.len(), event_id),
    )
    .map(|_| ())
    .map_err(|e| format!("Update event: {e}"))
}

fn set_members(conn: &Connection, event_id: i64, asset_ids: &[i64]) -> Result<(), String> {
    conn.execute("DELETE FROM event_assets WHERE event_id = ?1", [event_id])
        .map_err(|e| format!("Store event: {e}"))?;
    let mut insert = conn
        .prepare_cached("INSERT OR IGNORE INTO event_assets (event_id, asset_id) VALUES (?1, ?2)")
        .map_err(|e| format!("Store event: {e}"))?;
    for id in asset_ids {
        insert.execute((event_id, id)).map_err(|e| format!("Store event: {e}"))?;
    }
    Ok(())
}

/// Writes events. Each automatic event reuses the id (and user title) of the
/// old automatic event it mostly overlaps.
fn store(conn: &mut Connection, automatic: &[Built], manual: &[(i64, Option<Built>)]) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| format!("Begin events: {e}"))?;
    for (event_id, built) in manual {
        match built {
            Some(event) => {
                update_event(&tx, *event_id, event)?;
                set_members(&tx, *event_id, &event.asset_ids)?;
            }
            None => {
                tx.execute("DELETE FROM event_assets WHERE event_id = ?1", [event_id])
                    .and_then(|_| tx.execute("DELETE FROM events WHERE id = ?1", [event_id]))
                    .map_err(|e| format!("Remove event: {e}"))?;
            }
        }
    }
    let old_membership: HashMap<i64, i64> = {
        let mut stmt = tx
            .prepare("SELECT ea.asset_id, ea.event_id FROM event_assets ea JOIN events e ON e.id = ea.event_id WHERE e.manual = 0")
            .map_err(|e| format!("Read events: {e}"))?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|e| format!("Read events: {e}"))?;
        rows.collect::<Result<_, _>>().map_err(|e| format!("Read events: {e}"))?
    };
    tx.execute("DELETE FROM event_assets WHERE event_id IN (SELECT id FROM events WHERE manual = 0)", [])
        .map_err(|e| format!("Clear events: {e}"))?;
    let mut reused = HashSet::new();
    for event in automatic {
        let mut overlaps: HashMap<i64, usize> = HashMap::new();
        for id in &event.asset_ids {
            if let Some(&old) = old_membership.get(id) {
                *overlaps.entry(old).or_default() += 1;
            }
        }
        let previous = overlaps
            .into_iter()
            .filter(|&(old, count)| count * 2 >= event.asset_ids.len() && !reused.contains(&old))
            .max_by_key(|&(old, count)| (count, -old))
            .map(|(old, _)| old);
        let event_id = match previous {
            Some(old) => {
                update_event(&tx, old, event)?;
                old
            }
            None => {
                tx.execute(
                    "INSERT INTO events (kind, place_id, start_at, end_at, cover_asset_id, asset_count, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    (
                        event.kind,
                        event.place_id,
                        &event.start_at,
                        &event.end_at,
                        event.cover,
                        event.asset_ids.len(),
                        Local::now().to_rfc3339(),
                    ),
                )
                .map_err(|e| format!("Create event: {e}"))?;
                tx.last_insert_rowid()
            }
        };
        reused.insert(event_id);
        set_members(&tx, event_id, &event.asset_ids)?;
    }
    tx.execute("DELETE FROM events WHERE id NOT IN (SELECT DISTINCT event_id FROM event_assets)", [])
        .map_err(|e| format!("Remove old events: {e}"))?;
    tx.commit().map_err(|e| format!("Commit events: {e}"))
}

/// Forces the next `refresh` to rebuild (after an edit).
fn invalidate(conn: &Connection) -> Result<(), String> {
    conn.execute("DELETE FROM meta WHERE key = 'events_signature'", [])
        .map(|_| ())
        .map_err(|e| format!("Reset events state: {e}"))
}

// ---------------------------------------------------------------------------
// Edits (they make events manual, so rebuilds keep them)
// ---------------------------------------------------------------------------

fn event_members(conn: &Connection, event_id: i64) -> Result<Vec<i64>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT ea.asset_id FROM event_assets ea JOIN assets a ON a.id = ea.asset_id
             WHERE ea.event_id = ?1 ORDER BY COALESCE(a.captured_at, a.imported_at), a.id",
        )
        .map_err(|e| format!("Read event: {e}"))?;
    let rows = stmt.query_map([event_id], |row| row.get(0)).map_err(|e| format!("Read event: {e}"))?;
    rows.collect::<Result<_, _>>().map_err(|e| format!("Read event: {e}"))
}

/// Merges events into the first one (keeping the first user title found).
pub fn merge(conn: &mut Connection, event_ids: &[i64]) -> Result<i64, String> {
    let (&target, others) = event_ids.split_first().ok_or("No events to merge")?;
    let tx = conn.transaction().map_err(|e| format!("Begin merge: {e}"))?;
    let mut members = event_members(&tx, target)?;
    for &other in others.iter().filter(|&&id| id != target) {
        members.extend(event_members(&tx, other)?);
        tx.execute(
            "UPDATE events SET title = COALESCE(title, (SELECT title FROM events WHERE id = ?2)) WHERE id = ?1",
            (target, other),
        )
        .and_then(|_| tx.execute("DELETE FROM event_assets WHERE event_id = ?1", [other]))
        .and_then(|_| tx.execute("DELETE FROM events WHERE id = ?1", [other]))
        .map_err(|e| format!("Merge events: {e}"))?;
    }
    set_members(&tx, target, &members)?;
    tx.execute("UPDATE events SET manual = 1 WHERE id = ?1", [target])
        .map_err(|e| format!("Merge events: {e}"))?;
    invalidate(&tx)?;
    tx.commit().map_err(|e| format!("Commit merge: {e}"))?;
    Ok(target)
}

/// Splits an event: photos from `first_asset_id` on form a new event.
pub fn split(conn: &mut Connection, event_id: i64, first_asset_id: i64) -> Result<i64, String> {
    let tx = conn.transaction().map_err(|e| format!("Begin split: {e}"))?;
    let members = event_members(&tx, event_id)?;
    let at = members
        .iter()
        .position(|&id| id == first_asset_id)
        .filter(|&at| at > 0)
        .ok_or("Choose a photo after the first one of the event")?;
    let (start, end): (String, String) = tx
        .query_row("SELECT start_at, end_at FROM events WHERE id = ?1", [event_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|e| format!("Read event: {e}"))?;
    tx.execute(
        "INSERT INTO events (start_at, end_at, asset_count, manual, created_at) VALUES (?1, ?2, ?3, 1, ?4)",
        (&start, &end, members.len() - at, Local::now().to_rfc3339()),
    )
    .map_err(|e| format!("Split event: {e}"))?;
    let new_event = tx.last_insert_rowid();
    set_members(&tx, event_id, &members[..at])?;
    set_members(&tx, new_event, &members[at..])?;
    tx.execute("UPDATE events SET manual = 1 WHERE id = ?1", [event_id])
        .map_err(|e| format!("Split event: {e}"))?;
    invalidate(&tx)?;
    tx.commit().map_err(|e| format!("Commit split: {e}"))?;
    Ok(new_event)
}

/// Removes photos from an event; they are not put in automatic events again.
pub fn remove_assets(conn: &mut Connection, event_id: i64, asset_ids: &[i64]) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| format!("Begin remove: {e}"))?;
    for id in asset_ids {
        tx.execute("DELETE FROM event_assets WHERE event_id = ?1 AND asset_id = ?2", (event_id, id))
            .and_then(|_| tx.execute("INSERT OR IGNORE INTO event_exclusions (asset_id) VALUES (?1)", [id]))
            .map_err(|e| format!("Remove from event: {e}"))?;
    }
    tx.execute("UPDATE events SET manual = 1 WHERE id = ?1", [event_id])
        .map_err(|e| format!("Remove from event: {e}"))?;
    invalidate(&tx)?;
    tx.commit().map_err(|e| format!("Commit remove: {e}"))
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct EventSummary {
    pub id: i64,
    /// User title; otherwise the UI composes one from kind, place and date.
    pub title: Option<String>,
    pub kind: Option<String>,
    pub place_name: Option<String>,
    pub country_code: Option<String>,
    pub start_at: String,
    pub end_at: String,
    pub asset_count: i64,
    pub cover_path: Option<String>,
    pub cover_version: i64,
    /// Named people in the event, most present first.
    pub people: Vec<String>,
    /// A person of the event whose birthday falls on the event's dates.
    pub birthday_of: Option<String>,
    pub manual: bool,
}

/// `MM-DD` of the person's birthday is within the event's days (which may
/// span New Year).
const BIRTHDAY_IN_EVENT: &str = "(
    (substr(e.start_at, 6, 5) <= substr(e.end_at, 6, 5)
      AND substr(pe.birthday, -5) BETWEEN substr(e.start_at, 6, 5) AND substr(e.end_at, 6, 5))
    OR (substr(e.start_at, 6, 5) > substr(e.end_at, 6, 5)
      AND (substr(pe.birthday, -5) >= substr(e.start_at, 6, 5) OR substr(pe.birthday, -5) <= substr(e.end_at, 6, 5))))";

/// Events, newest first.
pub fn list(conn: &Connection, root: &Path) -> Result<Vec<EventSummary>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT e.id, e.title, e.kind, p.name, p.country_code, e.start_at, e.end_at, e.asset_count,
                    v.rel_path, COALESCE(a.thumb_version, 0),
                    (SELECT group_concat(name, char(31)) FROM (
                       SELECT pe.name FROM event_assets ea
                       JOIN faces f ON f.asset_id = ea.asset_id
                       JOIN people pe ON pe.id = f.person_id
                       WHERE ea.event_id = e.id AND pe.name IS NOT NULL AND pe.hidden = 0
                       GROUP BY pe.id ORDER BY COUNT(*) DESC, pe.name LIMIT 4)),
                    (SELECT pe.name FROM event_assets ea
                       JOIN faces f ON f.asset_id = ea.asset_id
                       JOIN people pe ON pe.id = f.person_id
                       WHERE ea.event_id = e.id AND pe.name IS NOT NULL AND pe.hidden = 0
                         AND pe.birthday IS NOT NULL AND {BIRTHDAY_IN_EVENT}
                       GROUP BY pe.id ORDER BY COUNT(*) DESC LIMIT 1),
                    e.manual
             FROM events e
             LEFT JOIN places p ON p.id = e.place_id
             LEFT JOIN assets a ON a.id = e.cover_asset_id
             LEFT JOIN asset_variants v ON v.asset_id = e.cover_asset_id AND v.variant_type = 'medium_thumb'
             ORDER BY e.start_at DESC"
        ))
        .map_err(|e| format!("List events: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(EventSummary {
                id: row.get(0)?,
                title: row.get(1)?,
                kind: row.get(2)?,
                place_name: row.get(3)?,
                country_code: row.get(4)?,
                start_at: row.get(5)?,
                end_at: row.get(6)?,
                asset_count: row.get(7)?,
                cover_path: row
                    .get::<_, Option<String>>(8)?
                    .map(|key| storage::path_string(&storage::resolve(root, &key))),
                cover_version: row.get(9)?,
                people: row
                    .get::<_, Option<String>>(10)?
                    .map(|names| names.split('\u{1f}').map(str::to_string).collect())
                    .unwrap_or_default(),
                birthday_of: row.get(11)?,
                manual: row.get(12)?,
            })
        })
        .map_err(|e| format!("List events: {e}"))?;
    rows.collect::<Result<_, _>>().map_err(|e| format!("List events: {e}"))
}

/// Sets a user title (`None` or empty goes back to the automatic title).
pub fn rename(conn: &Connection, event_id: i64, title: Option<&str>) -> Result<(), String> {
    let title = title.map(str::trim).filter(|t| !t.is_empty());
    conn.execute("UPDATE events SET title = ?1 WHERE id = ?2", (title, event_id))
        .map(|_| ())
        .map_err(|e| format!("Rename event: {e}"))
}

#[cfg(test)]
mod eval;

#[cfg(test)]
mod tests;
