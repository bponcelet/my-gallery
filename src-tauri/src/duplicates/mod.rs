//! Duplicates: items showing the same picture (the same shot in another
//! format or size, re-saved or shared copies, near-identical shots).
//!
//! The `duplicates` analyzer stores a fingerprint of each item: its small
//! thumbnail as 32×32 grayscale, and locality-sensitive hash keys of it.
//! After a run, items sharing a key are compared, and those whose
//! fingerprints correlate at [`SAME_PICTURE`] or more are recorded as pairs.
//! (On a real library, every HEIC/JPEG copy of a shot scored 1.0, while
//! photos of a burst a second apart scored about 0.5.) Sets are the groups
//! of items linked by pairs, minus those the user said are not duplicates.

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{
    collections::{hash_map::Entry, HashMap, HashSet},
    path::Path,
    sync::OnceLock,
};

use crate::{
    analysis::{AnalysisItem, Analyzer},
    config::Settings,
    fts, media, storage,
};

const SIDE: u32 = 32;
const PIXELS: usize = (SIDE * SIDE) as usize;
/// Fingerprints correlating this much are the same picture.
const SAME_PICTURE: f32 = 0.99;
/// Flatter images (blank frames, plain screenshots) look alike without being
/// copies: they get no fingerprint. Standard deviation of the gray levels.
const MIN_CONTRAST: f32 = 4.0;
/// Hash tables × bits per key. Same pictures (correlation 0.99, an angle of
/// 8°) share at least one key with a probability above 99%, unrelated ones
/// (angle about 90°) one time in 8,000.
const TABLES: usize = 8;
const BITS: usize = 16;
/// Shots of one camera this close (seconds) are a burst, not copies.
const SHOTS_WITHIN: i64 = 120;
/// Videos are copies only if their durations match (seconds).
const MAX_DURATION_GAP: f64 = 1.0;

/// Random hyperplanes of the hash keys (fixed, so keys stay comparable).
fn hyperplanes() -> &'static [f32] {
    static PLANES: OnceLock<Vec<f32>> = OnceLock::new();
    PLANES.get_or_init(|| {
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        (0..TABLES * BITS * PIXELS)
            .map(|_| {
                // Sum of uniforms: close to a normal distribution, which
                // makes the probability of a shared bit depend on the angle.
                (0..4)
                    .map(|_| {
                        state ^= state << 13;
                        state ^= state >> 7;
                        state ^= state << 17;
                        (state >> 40) as f32 / (1u64 << 24) as f32 - 0.5
                    })
                    .sum()
            })
            .collect()
    })
}

/// Grayscale levels centered on their mean and scaled to length 1, or `None`
/// for a flat image.
fn normalized(pixels: &[u8]) -> Option<Vec<f32>> {
    let mean = pixels.iter().map(|&p| p as f32).sum::<f32>() / pixels.len() as f32;
    let mut values: Vec<f32> = pixels.iter().map(|&p| p as f32 - mean).collect();
    let norm = values.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm / (pixels.len() as f32).sqrt() < MIN_CONTRAST {
        return None;
    }
    values.iter_mut().for_each(|v| *v /= norm);
    Some(values)
}

fn keys(values: &[f32]) -> Vec<u16> {
    let planes = hyperplanes();
    (0..TABLES)
        .map(|table| {
            (0..BITS).fold(0u16, |key, bit| {
                let plane = &planes[(table * BITS + bit) * PIXELS..][..PIXELS];
                let side = plane.iter().zip(values).map(|(p, v)| p * v).sum::<f32>() >= 0.0;
                key | ((side as u16) << bit)
            })
        })
        .collect()
}

fn correlation(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// The 32×32 grayscale fingerprint of an image.
pub fn fingerprint(image: &image::DynamicImage) -> Vec<u8> {
    image.resize_exact(SIDE, SIDE, image::imageops::FilterType::Triangle).to_luma8().into_raw()
}

/// Stores the fingerprint of an item (none for a flat image).
pub fn store_fingerprint(conn: &Connection, asset_id: i64, pixels: &[u8]) -> Result<(), String> {
    conn.execute("DELETE FROM asset_fingerprints WHERE asset_id = ?1", [asset_id])
        .map_err(|e| format!("Store fingerprint: {e}"))?;
    let Some(values) = normalized(pixels) else { return Ok(()) };
    let keys: Vec<u8> = keys(&values).iter().flat_map(|key| key.to_le_bytes()).collect();
    conn.execute(
        "INSERT INTO asset_fingerprints (asset_id, pixels, keys) VALUES (?1, ?2, ?3)",
        (asset_id, pixels, keys),
    )
    .map(|_| ())
    .map_err(|e| format!("Store fingerprint: {e}"))
}

pub struct DuplicateAnalyzer;

impl Analyzer for DuplicateAnalyzer {
    fn kind(&self) -> &'static str {
        "duplicates"
    }

    fn version(&self) -> i64 {
        1
    }

    fn ready(&self, _settings: &Settings) -> bool {
        true
    }

    fn analyze(&self, conn: &Connection, root: &Path, item: &AnalysisItem) -> Result<(), String> {
        // Thumbnails are small, local even for offloaded items, and rotated.
        let thumbnail = storage::resolve(root, &storage::small_thumb_key(&item.sha256)?);
        let image = image::open(&thumbnail).map_err(|e| format!("Decode {}: {e}", thumbnail.display()))?;
        store_fingerprint(conn, item.asset_id, &fingerprint(&image))
    }

    fn finish(&self, conn: &mut Connection) -> Result<(), String> {
        find_pairs(conn).map(|_| ())
    }
}

// ---------------------------------------------------------------------------
// Pairs
// ---------------------------------------------------------------------------

struct Candidate {
    id: i64,
    keys: Vec<u16>,
    video: bool,
    duration: Option<f64>,
    raw: bool,
}

fn is_raw_format(format: Option<&str>) -> bool {
    format.is_some_and(|format| media::RAW_EXTENSIONS.contains(&format.to_lowercase().as_str()))
}

/// Records every pair of items showing the same picture; returns how many.
pub fn find_pairs(conn: &mut Connection) -> Result<usize, String> {
    let candidates: Vec<Candidate> = {
        let mut stmt = conn
            .prepare(
                "SELECT a.id, f.keys, a.media_type = 'video', a.duration, a.format
                 FROM asset_fingerprints f JOIN assets a ON a.id = f.asset_id
                 WHERE a.deleted_at IS NULL",
            )
            .map_err(|e| format!("Read fingerprints: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(Candidate {
                    id: row.get(0)?,
                    keys: row.get::<_, Vec<u8>>(1)?.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect(),
                    video: row.get(2)?,
                    duration: row.get(3)?,
                    raw: is_raw_format(row.get::<_, Option<String>>(4)?.as_deref()),
                })
            })
            .map_err(|e| format!("Read fingerprints: {e}"))?;
        rows.collect::<Result<_, _>>().map_err(|e| format!("Read fingerprints: {e}"))?
    };

    let mut buckets: HashMap<(usize, u16), Vec<usize>> = HashMap::new();
    for (index, candidate) in candidates.iter().enumerate() {
        for (table, &key) in candidate.keys.iter().enumerate().take(TABLES) {
            buckets.entry((table, key)).or_default().push(index);
        }
    }
    let mut pairs: HashSet<(usize, usize)> = HashSet::new();
    for members in buckets.values() {
        for (k, &i) in members.iter().enumerate() {
            for &j in &members[k + 1..] {
                let (a, b) = (&candidates[i], &candidates[j]);
                // A RAW file and its JPEG are kept together on purpose.
                if a.video != b.video || a.raw != b.raw {
                    continue;
                }
                if a.video && (a.duration.unwrap_or(0.0) - b.duration.unwrap_or(0.0)).abs() > MAX_DURATION_GAP {
                    continue;
                }
                pairs.insert((i.min(j), i.max(j)));
            }
        }
    }

    let mut values: HashMap<usize, Option<Vec<f32>>> = HashMap::new();
    let mut found = Vec::new();
    {
        let mut stmt = conn
            .prepare_cached("SELECT pixels FROM asset_fingerprints WHERE asset_id = ?1")
            .map_err(|e| format!("Read fingerprint: {e}"))?;
        let mut load = |index: usize| -> Result<Option<Vec<f32>>, String> {
            let pixels: Option<Vec<u8>> = stmt
                .query_row([candidates[index].id], |row| row.get(0))
                .optional()
                .map_err(|e| format!("Read fingerprint: {e}"))?;
            Ok(pixels.filter(|p| p.len() == PIXELS).and_then(|p| normalized(&p)))
        };
        for &(i, j) in &pairs {
            for index in [i, j] {
                if let Entry::Vacant(entry) = values.entry(index) {
                    entry.insert(load(index)?);
                }
            }
            if let (Some(Some(a)), Some(Some(b))) = (values.get(&i), values.get(&j)) {
                let similarity = correlation(a, b);
                if similarity >= SAME_PICTURE {
                    let (a, b) = (candidates[i].id, candidates[j].id);
                    found.push((a.min(b), a.max(b), similarity));
                }
            }
        }
    }

    let tx = conn.transaction().map_err(|e| format!("Begin duplicates: {e}"))?;
    tx.execute("DELETE FROM duplicate_pairs", []).map_err(|e| format!("Clear duplicates: {e}"))?;
    for (a, b, similarity) in &found {
        tx.execute("INSERT INTO duplicate_pairs (a, b, similarity) VALUES (?1, ?2, ?3)", (a, b, similarity))
            .map_err(|e| format!("Record duplicates: {e}"))?;
    }
    tx.commit().map_err(|e| format!("Commit duplicates: {e}"))?;
    Ok(found.len())
}

// ---------------------------------------------------------------------------
// Sets
// ---------------------------------------------------------------------------

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct DuplicateItem {
    pub id: i64,
    pub file_name: String,
    pub media_type: String,
    pub format: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub file_size: Option<i64>,
    pub duration: Option<f64>,
    pub captured_at: Option<String>,
    pub favorite: bool,
    pub thumb_path: Option<String>,
    pub thumb_version: i64,
    #[serde(skip)]
    camera_model: Option<String>,
    #[serde(skip)]
    has_location: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct DuplicateSet {
    /// `copies` (the same shot in another format, size or file) or `shots`
    /// (separate near-identical shots of the same camera).
    pub kind: String,
    /// Items, the suggested one to keep first.
    pub items: Vec<DuplicateItem>,
}

fn find_root(parent: &mut HashMap<i64, i64>, id: i64) -> i64 {
    let mut root = id;
    while let Some(&next) = parent.get(&root).filter(|&&next| next != root) {
        root = next;
    }
    parent.insert(id, root);
    root
}

/// Rank of the item to keep: the most pixels, then the original format, a
/// favorite, the most information, the largest file, the first imported.
fn keep_rank(item: &DuplicateItem, kind: &str) -> impl Ord {
    let pixels = item.width.unwrap_or(0) * item.height.unwrap_or(0);
    let format = match item.format.as_deref().map(str::to_lowercase).as_deref() {
        Some("heic" | "heif") => 2,
        Some("png" | "tif" | "tiff") => 1,
        _ => 0,
    };
    // Shots are all originals: the largest file usually has the most detail.
    let size = item.file_size.unwrap_or(0);
    (
        if kind == "shots" { 0 } else { pixels },
        item.favorite,
        if kind == "shots" { 0 } else { format },
        item.captured_at.is_some(),
        item.has_location,
        size,
        std::cmp::Reverse(item.id),
    )
}

/// File name without extension, lowercase.
fn stem(name: &str) -> String {
    name.rsplit_once('.').map_or(name, |(stem, _)| stem).to_lowercase()
}

/// Camera file names end with a counter (`IMG_2541`, `DSCF2045`).
fn counter(stem: &str) -> Option<(&str, u64)> {
    let digits = stem.len() - stem.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 || digits > 6 {
        return None;
    }
    let (prefix, number) = stem.split_at(stem.len() - digits);
    Some((prefix, number.parse().ok()?))
}

/// Shots a camera took one after the other (a burst): the same size and
/// format, their own file names (not a renamed or re-exported copy) and
/// taken by the same camera within [`SHOTS_WITHIN`], or numbered close by.
fn separate_shots(a: &DuplicateItem, b: &DuplicateItem) -> bool {
    let same_kind = a.width == b.width
        && a.height == b.height
        && a.format.as_deref().map(str::to_lowercase) == b.format.as_deref().map(str::to_lowercase);
    let (stem_a, stem_b) = (stem(&a.file_name), stem(&b.file_name));
    if !same_kind || stem_a.contains(&stem_b) || stem_b.contains(&stem_a) {
        return false;
    }
    let same_camera = a.camera_model.is_some() && a.camera_model == b.camera_model;
    let instant = |item: &DuplicateItem| item.captured_at.as_deref().and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok());
    let close_in_time = match (instant(a), instant(b)) {
        (Some(x), Some(y)) => (x - y).num_seconds().abs() <= SHOTS_WITHIN,
        _ => false,
    };
    let close_in_number = match (counter(&stem_a), counter(&stem_b)) {
        (Some((prefix_a, x)), Some((prefix_b, y))) => prefix_a == prefix_b && x.abs_diff(y) <= 50,
        _ => false,
    };
    (same_camera && close_in_time) || close_in_number
}

/// Separate shots (the user picks one), or copies of one shot.
fn set_kind(items: &[DuplicateItem]) -> &'static str {
    if items[1..].iter().all(|item| separate_shots(&items[0], item)) {
        "shots"
    } else {
        "copies"
    }
}

/// Visible duplicate sets, newest first.
pub fn list_sets(conn: &Connection, root: &Path) -> Result<Vec<DuplicateSet>, String> {
    let mut parent: HashMap<i64, i64> = HashMap::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT p.a, p.b FROM duplicate_pairs p
                 JOIN assets x ON x.id = p.a AND x.deleted_at IS NULL AND x.hidden = 0
                 JOIN assets y ON y.id = p.b AND y.deleted_at IS NULL AND y.hidden = 0
                 WHERE NOT EXISTS (SELECT 1 FROM duplicate_dismissals d WHERE d.a = p.a AND d.b = p.b)",
            )
            .map_err(|e| format!("Read duplicates: {e}"))?;
        let rows = stmt
            .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))
            .map_err(|e| format!("Read duplicates: {e}"))?;
        for row in rows {
            let (a, b) = row.map_err(|e| format!("Read duplicates: {e}"))?;
            let (root_a, root_b) = (find_root(&mut parent, a), find_root(&mut parent, b));
            if root_a != root_b {
                parent.insert(root_a, root_b);
            }
        }
    }
    let ids: Vec<i64> = parent.keys().copied().collect();
    let mut groups: HashMap<i64, Vec<DuplicateItem>> = HashMap::new();
    let mut stmt = conn
        .prepare_cached(
            "SELECT a.id, a.file_name, COALESCE(a.media_type, 'image'), a.format, a.width, a.height, a.file_size,
                    a.duration, a.captured_at, a.favorite, v.rel_path, a.thumb_version, a.camera_model,
                    a.latitude IS NOT NULL
             FROM assets a
             LEFT JOIN asset_variants v ON v.asset_id = a.id AND v.variant_type = 'medium_thumb'
             WHERE a.id = ?1",
        )
        .map_err(|e| format!("Read duplicate: {e}"))?;
    for id in ids {
        let item = stmt
            .query_row([id], |row| {
                Ok(DuplicateItem {
                    id: row.get(0)?,
                    file_name: row.get(1)?,
                    media_type: row.get(2)?,
                    format: row.get(3)?,
                    width: row.get(4)?,
                    height: row.get(5)?,
                    file_size: row.get(6)?,
                    duration: row.get(7)?,
                    captured_at: row.get(8)?,
                    favorite: row.get(9)?,
                    thumb_path: row
                        .get::<_, Option<String>>(10)?
                        .map(|key| storage::path_string(&storage::resolve(root, &key))),
                    thumb_version: row.get(11)?,
                    camera_model: row.get(12)?,
                    has_location: row.get(13)?,
                })
            })
            .map_err(|e| format!("Read duplicate: {e}"))?;
        let group = find_root(&mut parent, id);
        groups.entry(group).or_default().push(item);
    }
    let mut sets: Vec<DuplicateSet> = groups
        .into_values()
        .map(|mut items| {
            let kind = set_kind(&items);
            items.sort_by_key(|item| std::cmp::Reverse(keep_rank(item, kind)));
            DuplicateSet { kind: kind.to_string(), items }
        })
        .collect();
    sets.sort_by(|a, b| {
        let date = |set: &DuplicateSet| set.items.iter().filter_map(|i| i.captured_at.clone()).max();
        date(b).cmp(&date(a)).then(b.items[0].id.cmp(&a.items[0].id))
    });
    Ok(sets)
}

/// The item to keep and the duplicates it replaces.
#[derive(Deserialize, Clone, Debug)]
pub struct DuplicateMerge {
    pub keep: i64,
    pub others: Vec<i64>,
}

/// Keeps one item of each set and moves the others to Recently Deleted. The
/// kept item gets what only the others had: favorite, title, caption, date,
/// location, albums, keywords and edited events.
pub fn merge(conn: &mut Connection, merges: &[DuplicateMerge]) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| format!("Begin merge: {e}"))?;
    let now = chrono::Local::now().to_rfc3339();
    for merge in merges {
        let keep = merge.keep;
        for &other in merge.others.iter().filter(|&&other| other != keep) {
            for sql in [
                "UPDATE assets SET favorite = 1 WHERE id = ?1 AND (SELECT favorite FROM assets WHERE id = ?2) = 1",
                "UPDATE assets SET title = (SELECT title FROM assets WHERE id = ?2) WHERE id = ?1 AND title IS NULL",
                "UPDATE assets SET caption = (SELECT caption FROM assets WHERE id = ?2) WHERE id = ?1 AND caption IS NULL",
                "UPDATE assets SET captured_at = (SELECT captured_at FROM assets WHERE id = ?2) WHERE id = ?1 AND captured_at IS NULL",
                "UPDATE assets SET (latitude, longitude, place_id, location_scanned) =
                   (SELECT latitude, longitude, place_id, location_scanned FROM assets WHERE id = ?2)
                 WHERE id = ?1 AND latitude IS NULL AND (SELECT latitude FROM assets WHERE id = ?2) IS NOT NULL",
                "INSERT OR IGNORE INTO album_assets (album_id, asset_id) SELECT album_id, ?1 FROM album_assets WHERE asset_id = ?2",
                "INSERT OR IGNORE INTO asset_keywords (asset_id, keyword_id) SELECT ?1, keyword_id FROM asset_keywords WHERE asset_id = ?2",
                "INSERT OR IGNORE INTO event_assets (event_id, asset_id)
                   SELECT ea.event_id, ?1 FROM event_assets ea JOIN events e ON e.id = ea.event_id
                   WHERE ea.asset_id = ?2 AND e.manual = 1",
            ] {
                tx.execute(sql, (keep, other)).map_err(|e| format!("Merge duplicates: {e}"))?;
            }
            tx.execute("UPDATE assets SET deleted_at = ?1 WHERE id = ?2 AND deleted_at IS NULL", (&now, other))
                .map_err(|e| format!("Merge duplicates: {e}"))?;
        }
        fts::reindex(&tx, keep)?;
    }
    tx.commit().map_err(|e| format!("Commit merge: {e}"))
}

/// "Not duplicates": these items are never shown together again.
pub fn dismiss(conn: &mut Connection, asset_ids: &[i64]) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| format!("Begin dismiss: {e}"))?;
    for (k, &a) in asset_ids.iter().enumerate() {
        for &b in &asset_ids[k + 1..] {
            tx.execute(
                "INSERT OR IGNORE INTO duplicate_dismissals (a, b) VALUES (?1, ?2)",
                (a.min(b), a.max(b)),
            )
            .map_err(|e| format!("Dismiss duplicates: {e}"))?;
        }
    }
    tx.commit().map_err(|e| format!("Commit dismiss: {e}"))
}

#[cfg(test)]
mod eval;
#[cfg(test)]
mod tests;
