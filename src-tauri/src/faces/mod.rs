//! Faces and People.
//!
//! The `faces` analyzer detects faces (YuNet), stores each with a 128-d
//! identity embedding (SFace) and a small crop. After each run, `organize`
//! assigns new faces to known people (similar to their average face) and
//! groups the remaining ones into new, unnamed people. Users name, merge and
//! correct people; corrections are kept (`confirmed`, `face_rejections`).
//!
//! Face data is biometric data: the feature is off by default, everything
//! stays on this computer, it can be deleted at once, and it is removed from
//! the database snapshots copied to storage targets.

pub mod models;

use chrono::Local;
use image::{imageops::FilterType, GenericImageView};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use crate::{
    analysis::{AnalysisItem, Analyzer},
    config::Settings,
    media,
    model_store::{self, ModelSpec},
    semantic::encoders::{dot, from_blob, to_blob},
    storage,
};
use models::{align, FaceDetector, FaceRecognizer, EMBEDDING_DIM};

/// Faces are searched on this size of image.
const IMAGE_EDGE: u32 = 1600;
/// YuNet's usual threshold; lower scores include animal faces.
const MIN_DETECTION_SCORE: f32 = 0.9;
/// Smaller faces (in the analyzed image) are too blurry to recognize.
const MIN_FACE_PIXELS: f32 = 40.0;
/// Two faces are linked when their embeddings are this similar…
const CLUSTER_SIMILARITY: f32 = 0.5;
/// …and two groups merge only if all their faces are this similar to each
/// other on average (prevents chains of look-alikes; unrelated faces are
/// about 0.18).
const GROUP_SIMILARITY: f32 = 0.35;
/// A new face joins a person whose faces are this similar to it on average
/// (and one of them at least [`CLUSTER_SIMILARITY`]).
const ASSIGN_SIMILARITY: f32 = 0.35;
/// Groups need this many faces to become a (unnamed) person.
const MIN_GROUP_FACES: usize = 3;
const CROP_SIZE: u32 = 160;
pub const CROPS_DIR: &str = "faces";

pub const DETECTOR_MODEL: ModelSpec = ModelSpec {
    id: "face-detector",
    name: "YuNet face detector",
    feature: "faces",
    file_name: "face-detection-yunet-2023mar.onnx",
    url: "https://media.githubusercontent.com/media/opencv/opencv_zoo/47534e27c9851bb1128ccc0102f1145e27f23f98/models/face_detection_yunet/face_detection_yunet_2023mar.onnx",
    sha256: "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4",
    size: 232_589,
    license: "MIT",
    license_url: "https://github.com/opencv/opencv_zoo/blob/main/models/face_detection_yunet/LICENSE",
};

pub const RECOGNIZER_MODEL: ModelSpec = ModelSpec {
    id: "face-recognizer",
    name: "SFace face recognizer",
    feature: "faces",
    file_name: "face-recognition-sface-2021dec.onnx",
    url: "https://media.githubusercontent.com/media/opencv/opencv_zoo/47534e27c9851bb1128ccc0102f1145e27f23f98/models/face_recognition_sface/face_recognition_sface_2021dec.onnx",
    sha256: "0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79",
    size: 38_696_353,
    license: "Apache 2.0",
    license_url: "https://github.com/opencv/opencv_zoo/blob/main/models/face_recognition_sface/LICENSE",
};

/// People is on and its models are downloaded.
pub fn ready(settings: &Settings, models_dir: &Path) -> bool {
    settings.people
        && [&DETECTOR_MODEL, &RECOGNIZER_MODEL].iter().all(|spec| model_store::is_installed(models_dir, spec))
}

static DETECTOR: Mutex<Option<Arc<FaceDetector>>> = Mutex::new(None);
static RECOGNIZER: Mutex<Option<Arc<FaceRecognizer>>> = Mutex::new(None);

fn detector(models_dir: &Path) -> Result<Arc<FaceDetector>, String> {
    let mut detector = DETECTOR.lock().unwrap_or_else(|e| e.into_inner());
    if detector.is_none() {
        *detector = Some(Arc::new(FaceDetector::load(&model_store::path(models_dir, &DETECTOR_MODEL))?));
    }
    Ok(detector.clone().expect("loaded above"))
}

fn recognizer(models_dir: &Path) -> Result<Arc<FaceRecognizer>, String> {
    let mut recognizer = RECOGNIZER.lock().unwrap_or_else(|e| e.into_inner());
    if recognizer.is_none() {
        *recognizer = Some(Arc::new(FaceRecognizer::load(&model_store::path(models_dir, &RECOGNIZER_MODEL))?));
    }
    Ok(recognizer.clone().expect("loaded above"))
}

/// Releases the models (before their files are deleted).
pub fn unload() {
    *DETECTOR.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *RECOGNIZER.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

// ---------------------------------------------------------------------------
// Analysis
// ---------------------------------------------------------------------------

/// A face found in an image: box in 0–1 coordinates of the displayed image.
pub struct FoundFace {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub score: f32,
    pub embedding: Vec<f32>,
    pub crop: image::DynamicImage,
}

/// Detects and describes the faces of an image.
pub fn find_faces(models_dir: &Path, image: &image::DynamicImage) -> Result<Vec<FoundFace>, String> {
    let (width, height) = image.dimensions();
    let rgb = image.to_rgb8();
    let mut faces = Vec::new();
    for detection in detector(models_dir)?.detect(image, MIN_DETECTION_SCORE)? {
        if detection.width.min(detection.height) < MIN_FACE_PIXELS {
            continue;
        }
        let embedding = recognizer(models_dir)?.embed(&align(&rgb, &detection.landmarks))?;
        // Square crop around the face, with some margin.
        let side = (detection.width.max(detection.height) * 1.6).min(width.min(height) as f32);
        let center = (detection.x + detection.width / 2.0, detection.y + detection.height / 2.0);
        let left = (center.0 - side / 2.0).clamp(0.0, width as f32 - side) as u32;
        let top = (center.1 - side / 2.0).clamp(0.0, height as f32 - side) as u32;
        let crop = image.crop_imm(left, top, side as u32, side as u32).resize_exact(CROP_SIZE, CROP_SIZE, FilterType::CatmullRom);
        faces.push(FoundFace {
            x: (detection.x / width as f32).clamp(0.0, 1.0),
            y: (detection.y / height as f32).clamp(0.0, 1.0),
            width: (detection.width / width as f32).clamp(0.0, 1.0),
            height: (detection.height / height as f32).clamp(0.0, 1.0),
            score: detection.score,
            embedding,
            crop,
        });
    }
    Ok(faces)
}

fn crop_key(sha256: &str, index: usize) -> String {
    format!("{CROPS_DIR}/{}/{}/{sha256}-{index}.jpg", &sha256[0..2], &sha256[2..4])
}

/// Replaces the faces of an item (keeping nothing from a previous analysis).
pub fn store_faces(conn: &Connection, root: &Path, asset_id: i64, sha256: &str, faces: &[FoundFace]) -> Result<(), String> {
    remove_asset_faces(conn, root, asset_id)?;
    for (index, face) in faces.iter().enumerate() {
        let key = crop_key(sha256, index);
        media::write_jpeg(&face.crop, &storage::resolve_for_write(root, &key)?, 85)?;
        conn.execute(
            "INSERT INTO faces (asset_id, x, y, width, height, score, embedding, crop_key, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            (
                asset_id,
                face.x,
                face.y,
                face.width,
                face.height,
                face.score,
                to_blob(&face.embedding),
                &key,
                Local::now().to_rfc3339(),
            ),
        )
        .map_err(|e| format!("Store face: {e}"))?;
    }
    Ok(())
}

/// Deletes the faces of an item and their crops.
pub fn remove_asset_faces(conn: &Connection, root: &Path, asset_id: i64) -> Result<(), String> {
    for key in crop_keys(conn, asset_id)? {
        let _ = fs::remove_file(storage::resolve(root, &key));
    }
    conn.execute(
        "DELETE FROM face_rejections WHERE face_id IN (SELECT id FROM faces WHERE asset_id = ?1)",
        [asset_id],
    )
    .and_then(|_| conn.execute("DELETE FROM faces WHERE asset_id = ?1", [asset_id]))
    .map(|_| ())
    .map_err(|e| format!("Remove faces: {e}"))
}

pub fn crop_keys(conn: &Connection, asset_id: i64) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare_cached("SELECT crop_key FROM faces WHERE asset_id = ?1 AND crop_key IS NOT NULL")
        .map_err(|e| format!("List face crops: {e}"))?;
    let rows = stmt
        .query_map([asset_id], |row| row.get(0))
        .map_err(|e| format!("List face crops: {e}"))?;
    rows.collect::<Result<_, _>>().map_err(|e| format!("List face crops: {e}"))
}

pub struct FaceAnalyzer {
    pub models_dir: PathBuf,
}

impl Analyzer for FaceAnalyzer {
    fn kind(&self) -> &'static str {
        "faces"
    }

    fn version(&self) -> i64 {
        1
    }

    fn ready(&self, settings: &Settings) -> bool {
        ready(settings, &self.models_dir)
    }

    fn analyze(&self, conn: &Connection, root: &Path, item: &AnalysisItem) -> Result<(), String> {
        let image = item.image(root, IMAGE_EDGE)?;
        let faces = find_faces(&self.models_dir, &image)?;
        store_faces(conn, root, item.asset_id, &item.sha256, &faces)
    }

    fn finish(&self, conn: &mut Connection) -> Result<(), String> {
        organize(conn).map(|_| ())
    }
}

// ---------------------------------------------------------------------------
// Grouping faces into people
// ---------------------------------------------------------------------------

#[derive(Debug, Default, PartialEq)]
pub struct OrganizeReport {
    pub assigned: usize,
    pub new_people: usize,
}

struct FaceRow {
    id: i64,
    asset_id: i64,
    embedding: Vec<f32>,
    person_id: Option<i64>,
    score: f32,
}

/// Faces of a group: their summed embeddings and the photos they are in.
/// The average similarity between the faces of two groups is the dot product
/// of their sums divided by both sizes. (The similarity of their normalized
/// average faces is not: a large mixed group averages to a generic face that
/// looks like everyone, and keeps growing.)
struct Group {
    sum: Vec<f32>,
    size: usize,
    photos: HashSet<i64>,
}

impl Group {
    fn new(embedding: &[f32], photo: i64) -> Self {
        Group { sum: embedding.to_vec(), size: 1, photos: HashSet::from([photo]) }
    }

    fn similarity(&self, other: &Group) -> f32 {
        dot(&self.sum, &other.sum) / (self.size * other.size) as f32
    }

    /// Two faces in the same photo are different people.
    fn shares_photo(&self, other: &Group) -> bool {
        let (small, large) = if self.photos.len() < other.photos.len() { (self, other) } else { (other, self) };
        small.photos.iter().any(|photo| large.photos.contains(photo))
    }

    fn absorb(&mut self, other: Group) {
        self.sum.iter_mut().zip(&other.sum).for_each(|(s, v)| *s += v);
        self.size += other.size;
        self.photos.extend(other.photos);
    }
}

fn find_root(parent: &mut [usize], mut node: usize) -> usize {
    while parent[node] != node {
        parent[node] = parent[parent[node]];
        node = parent[node];
    }
    node
}

/// Groups faces (embedding, photo): strongest links first, joining two
/// groups only when all their faces are similar on average and none of them
/// share a photo.
fn group_faces(faces: &[(&[f32], i64)]) -> Vec<Vec<usize>> {
    let mut links = Vec::new();
    for i in 0..faces.len() {
        for j in i + 1..faces.len() {
            if faces[i].1 == faces[j].1 {
                continue;
            }
            let similarity = dot(faces[i].0, faces[j].0);
            if similarity >= CLUSTER_SIMILARITY {
                links.push((similarity, i, j));
            }
        }
    }
    links.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut parent: Vec<usize> = (0..faces.len()).collect();
    let mut members: Vec<Vec<usize>> = (0..faces.len()).map(|i| vec![i]).collect();
    let mut groups: Vec<Option<Group>> = faces.iter().map(|&(embedding, photo)| Some(Group::new(embedding, photo))).collect();
    for (_, i, j) in links {
        let (a, b) = (find_root(&mut parent, i), find_root(&mut parent, j));
        if a == b {
            continue;
        }
        let (Some(group_a), Some(group_b)) = (&groups[a], &groups[b]) else { continue };
        if group_a.similarity(group_b) < GROUP_SIMILARITY || group_a.shares_photo(group_b) {
            continue;
        }
        parent[a] = b;
        let moved = std::mem::take(&mut members[a]);
        members[b].extend(moved);
        let moved = groups[a].take().expect("checked above");
        groups[b].as_mut().expect("checked above").absorb(moved);
    }
    members.into_iter().filter(|group| !group.is_empty()).collect()
}

/// Assigns unassigned faces to known people, then groups the rest into new
/// unnamed people. Faces a user removed from a person never return to them.
pub fn organize(conn: &mut Connection) -> Result<OrganizeReport, String> {
    let tx = conn.transaction().map_err(|e| format!("Begin organize: {e}"))?;
    let faces: Vec<FaceRow> = {
        let mut stmt = tx
            .prepare("SELECT f.id, f.asset_id, f.embedding, f.person_id, f.score FROM faces f JOIN assets a ON a.id = f.asset_id WHERE a.deleted_at IS NULL")
            .map_err(|e| format!("Read faces: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(FaceRow {
                    id: row.get(0)?,
                    asset_id: row.get(1)?,
                    embedding: from_blob(&row.get::<_, Vec<u8>>(2)?),
                    person_id: row.get(3)?,
                    score: row.get(4)?,
                })
            })
            .map_err(|e| format!("Read faces: {e}"))?;
        rows.collect::<Result<_, _>>().map_err(|e| format!("Read faces: {e}"))?
    };
    let rejections: HashSet<(i64, i64)> = {
        let mut stmt = tx
            .prepare("SELECT face_id, person_id FROM face_rejections")
            .map_err(|e| format!("Read rejections: {e}"))?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|e| format!("Read rejections: {e}"))?;
        rows.collect::<Result<_, _>>().map_err(|e| format!("Read rejections: {e}"))?
    };

    // Faces of each person (as a group, and one by one).
    let usable = || faces.iter().filter(|f| f.embedding.len() == EMBEDDING_DIM);
    let mut people: HashMap<i64, (Group, Vec<&[f32]>)> = HashMap::new();
    for face in usable() {
        if let Some(person) = face.person_id {
            let single = Group::new(&face.embedding, face.asset_id);
            match people.get_mut(&person) {
                Some((group, known)) => {
                    group.absorb(single);
                    known.push(&face.embedding);
                }
                None => {
                    people.insert(person, (single, vec![&face.embedding]));
                }
            }
        }
    }

    let mut report = OrganizeReport::default();
    let mut ungrouped: Vec<&FaceRow> = Vec::new();
    for face in usable().filter(|f| f.person_id.is_none()) {
        let single = Group::new(&face.embedding, face.asset_id);
        let best = people
            .iter()
            .filter(|(person, (group, _))| !rejections.contains(&(face.id, **person)) && !group.shares_photo(&single))
            .map(|(person, (group, _))| (*person, group.similarity(&single)))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        let close = best.filter(|&(person, similarity)| {
            similarity >= ASSIGN_SIMILARITY
                && people[&person].1.iter().any(|known| dot(known, &face.embedding) >= CLUSTER_SIMILARITY)
        });
        match close {
            Some((person, _)) => {
                tx.execute("UPDATE faces SET person_id = ?1 WHERE id = ?2", (person, face.id))
                    .map_err(|e| format!("Assign face: {e}"))?;
                // Another face of this photo cannot be them too.
                people.get_mut(&person).expect("found above").0.photos.insert(face.asset_id);
                report.assigned += 1;
            }
            None => ungrouped.push(face),
        }
    }

    let inputs: Vec<(&[f32], i64)> = ungrouped.iter().map(|f| (f.embedding.as_slice(), f.asset_id)).collect();
    for group in group_faces(&inputs).into_iter().filter(|g| g.len() >= MIN_GROUP_FACES) {
        let key_face = group.iter().map(|&i| ungrouped[i]).max_by(|a, b| a.score.total_cmp(&b.score)).map(|f| f.id);
        tx.execute(
            "INSERT INTO people (name, key_face_id, created_at) VALUES (NULL, ?1, ?2)",
            (key_face, Local::now().to_rfc3339()),
        )
        .map_err(|e| format!("Create person: {e}"))?;
        let person = tx.last_insert_rowid();
        for &i in &group {
            tx.execute("UPDATE faces SET person_id = ?1 WHERE id = ?2", (person, ungrouped[i].id))
                .map_err(|e| format!("Assign face: {e}"))?;
        }
        report.new_people += 1;
    }
    merge_unnamed_people(&tx, &rejections)?;
    tidy_people(&tx)?;
    tx.commit().map_err(|e| format!("Commit organize: {e}"))?;
    Ok(report)
}

/// Merges unnamed people that turn out to be the same person: groups made
/// from the first photos analyzed may only be linked by later ones. Named or
/// hidden people, and people a face was removed from, are left as they are.
fn merge_unnamed_people(conn: &Connection, rejections: &HashSet<(i64, i64)>) -> Result<(), String> {
    let mut groups: HashMap<i64, Group> = HashMap::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT f.person_id, f.asset_id, f.embedding FROM faces f JOIN people p ON p.id = f.person_id
                 WHERE p.name IS NULL AND p.hidden = 0",
            )
            .map_err(|e| format!("Read people: {e}"))?;
        let rows = stmt
            .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, from_blob(&row.get::<_, Vec<u8>>(2)?))))
            .map_err(|e| format!("Read people: {e}"))?;
        for row in rows {
            let (person, photo, embedding) = row.map_err(|e| format!("Read people: {e}"))?;
            if embedding.len() != EMBEDDING_DIM {
                continue;
            }
            let single = Group::new(&embedding, photo);
            match groups.get_mut(&person) {
                Some(group) => group.absorb(single),
                None => {
                    groups.insert(person, single);
                }
            }
        }
    }
    let corrected: HashSet<i64> = rejections.iter().map(|&(_, person)| person).collect();
    let ids: Vec<i64> = groups.keys().copied().filter(|id| !corrected.contains(id)).collect();
    let mut pairs = Vec::new();
    for (k, a) in ids.iter().enumerate() {
        for b in &ids[k + 1..] {
            let similarity = groups[a].similarity(&groups[b]);
            if similarity >= GROUP_SIMILARITY {
                pairs.push((similarity, *a, *b));
            }
        }
    }
    pairs.sort_by(|x, y| y.0.total_cmp(&x.0));
    let mut merged_into: HashMap<i64, i64> = HashMap::new();
    for (_, a, b) in pairs {
        if merged_into.contains_key(&a) || merged_into.contains_key(&b) {
            continue;
        }
        // Compare again: either may have grown since the pair was listed.
        let (group_a, group_b) = (&groups[&a], &groups[&b]);
        if group_a.similarity(group_b) < GROUP_SIMILARITY || group_a.shares_photo(group_b) {
            continue;
        }
        let (keep, drop) = if group_a.size >= group_b.size { (a, b) } else { (b, a) };
        conn.execute("UPDATE faces SET person_id = ?1 WHERE person_id = ?2", (keep, drop))
            .map_err(|e| format!("Merge people: {e}"))?;
        let moved = groups.remove(&drop).expect("listed above");
        groups.get_mut(&keep).expect("listed above").absorb(moved);
        merged_into.insert(drop, keep);
    }
    Ok(())
}

/// Removes unnamed people without faces and refreshes key faces.
fn tidy_people(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "
        DELETE FROM people WHERE name IS NULL AND id NOT IN (SELECT person_id FROM faces WHERE person_id IS NOT NULL);
        UPDATE people SET key_face_id = (
          SELECT f.id FROM faces f WHERE f.person_id = people.id ORDER BY f.confirmed DESC, f.score DESC LIMIT 1
        )
        WHERE key_face_id IS NULL OR key_face_id NOT IN (SELECT id FROM faces WHERE person_id = people.id);
        ",
    )
    .map_err(|e| format!("Tidy people: {e}"))
}

// ---------------------------------------------------------------------------
// People
// ---------------------------------------------------------------------------

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct PersonSummary {
    pub id: i64,
    pub name: Option<String>,
    pub face_count: i64,
    pub asset_count: i64,
    pub crop_path: Option<String>,
    pub hidden: bool,
    /// `YYYY-MM-DD`, or `--MM-DD` when the year is unknown.
    pub birthday: Option<String>,
}

/// People with visible faces: named ones first, then by number of photos.
pub fn list_people(conn: &Connection, root: &Path) -> Result<Vec<PersonSummary>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT p.id, p.name, COUNT(f.id), COUNT(DISTINCT f.asset_id), k.crop_key, p.hidden, p.birthday
             FROM people p
             JOIN faces f ON f.person_id = p.id
             JOIN assets a ON a.id = f.asset_id AND a.deleted_at IS NULL AND a.hidden = 0
             LEFT JOIN faces k ON k.id = p.key_face_id
             GROUP BY p.id
             ORDER BY p.name IS NULL, COUNT(DISTINCT f.asset_id) DESC, p.name COLLATE NOCASE",
        )
        .map_err(|e| format!("List people: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(PersonSummary {
                id: row.get(0)?,
                name: row.get(1)?,
                face_count: row.get(2)?,
                asset_count: row.get(3)?,
                crop_path: row
                    .get::<_, Option<String>>(4)?
                    .map(|key| storage::path_string(&storage::resolve(root, &key))),
                hidden: row.get(5)?,
                birthday: row.get(6)?,
            })
        })
        .map_err(|e| format!("List people: {e}"))?;
    rows.collect::<Result<_, _>>().map_err(|e| format!("List people: {e}"))
}

/// Names a person; their faces are then considered confirmed.
pub fn rename_person(conn: &Connection, person_id: i64, name: &str) -> Result<(), String> {
    let name = name.trim();
    conn.execute(
        "UPDATE people SET name = ?1 WHERE id = ?2",
        (if name.is_empty() { None } else { Some(name) }, person_id),
    )
    .and_then(|_| conn.execute("UPDATE faces SET confirmed = 1 WHERE person_id = ?1", [person_id]))
    .map(|_| ())
    .map_err(|e| format!("Rename person: {e}"))
}

/// Another person with this name (case-insensitive), to offer a merge.
pub fn find_by_name(conn: &Connection, name: &str, except: Option<i64>) -> Result<Option<i64>, String> {
    conn.query_row(
        "SELECT id FROM people WHERE name = ?1 COLLATE NOCASE AND id IS NOT ?2 ORDER BY id LIMIT 1",
        (name.trim(), except),
        |row| row.get(0),
    )
    .optional()
    .map_err(|e| format!("Find person: {e}"))
}

/// Moves the faces of `sources` to `target` and removes the sources.
pub fn merge_people(conn: &mut Connection, sources: &[i64], target: i64) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| format!("Begin merge: {e}"))?;
    merge_people_in(&tx, sources, target)?;
    tx.commit().map_err(|e| format!("Commit merge: {e}"))
}

/// [`merge_people`] inside the caller's transaction.
pub fn merge_people_in(tx: &Connection, sources: &[i64], target: i64) -> Result<(), String> {
    for &source in sources.iter().filter(|&&s| s != target) {
        tx.execute("UPDATE faces SET person_id = ?1, confirmed = 1 WHERE person_id = ?2", (target, source))
            .and_then(|_| tx.execute("UPDATE OR IGNORE face_rejections SET person_id = ?1 WHERE person_id = ?2", (target, source)))
            .and_then(|_| tx.execute("DELETE FROM face_rejections WHERE person_id = ?1", [source]))
            .and_then(|_| tx.execute("DELETE FROM people WHERE id = ?1", [source]))
            .map_err(|e| format!("Merge people: {e}"))?;
    }
    tidy_people(tx)
}

/// Sets a birthday (`YYYY-MM-DD` or `--MM-DD`), or clears it.
pub fn set_birthday(conn: &Connection, person_id: i64, birthday: Option<&str>) -> Result<(), String> {
    let birthday = birthday.map(str::trim).filter(|b| !b.is_empty());
    if let Some(value) = birthday {
        // 2000 is a leap year, so "--02-29" is accepted.
        let valid = match value.strip_prefix("--") {
            Some(month_day) => chrono::NaiveDate::parse_from_str(&format!("2000-{month_day}"), "%Y-%m-%d").is_ok(),
            None => chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").is_ok(),
        };
        if !valid {
            return Err(format!("Invalid birthday {value}"));
        }
    }
    conn.execute("UPDATE people SET birthday = ?1 WHERE id = ?2", (birthday, person_id))
        .map(|_| ())
        .map_err(|e| format!("Set birthday: {e}"))
}

pub fn set_person_hidden(conn: &Connection, person_id: i64, hidden: bool) -> Result<(), String> {
    conn.execute("UPDATE people SET hidden = ?1 WHERE id = ?2", (hidden, person_id))
        .map(|_| ())
        .map_err(|e| format!("Hide person: {e}"))
}

/// "Not this person": the face leaves the person and never returns to them.
pub fn remove_face_from_person(conn: &mut Connection, face_id: i64) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| format!("Begin remove face: {e}"))?;
    tx.execute(
        "INSERT OR IGNORE INTO face_rejections (face_id, person_id)
         SELECT id, person_id FROM faces WHERE id = ?1 AND person_id IS NOT NULL",
        [face_id],
    )
    .and_then(|_| tx.execute("UPDATE faces SET person_id = NULL, confirmed = 0 WHERE id = ?1", [face_id]))
    .map_err(|e| format!("Remove face: {e}"))?;
    tidy_people(&tx)?;
    tx.commit().map_err(|e| format!("Commit remove face: {e}"))
}

/// Gives a face a name: joins the person with that name, or a new one.
pub fn name_face(conn: &mut Connection, face_id: i64, name: &str) -> Result<i64, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("A name is required".into());
    }
    let tx = conn.transaction().map_err(|e| format!("Begin name face: {e}"))?;
    let person = name_face_in(&tx, face_id, name)?;
    tx.commit().map_err(|e| format!("Commit name face: {e}"))?;
    Ok(person)
}

/// [`name_face`] inside the caller's transaction.
pub fn name_face_in(tx: &Connection, face_id: i64, name: &str) -> Result<i64, String> {
    let name = name.trim();
    let person = match find_by_name(tx, name, None)? {
        Some(person) => person,
        None => {
            tx.execute(
                "INSERT INTO people (name, key_face_id, created_at) VALUES (?1, ?2, ?3)",
                (name, face_id, Local::now().to_rfc3339()),
            )
            .map_err(|e| format!("Create person: {e}"))?;
            tx.last_insert_rowid()
        }
    };
    tx.execute("DELETE FROM face_rejections WHERE face_id = ?1 AND person_id = ?2", (face_id, person))
        .and_then(|_| tx.execute("UPDATE faces SET person_id = ?1, confirmed = 1 WHERE id = ?2", (person, face_id)))
        .map_err(|e| format!("Name face: {e}"))?;
    tidy_people(tx)?;
    Ok(person)
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct AssetFace {
    pub id: i64,
    pub person_id: Option<i64>,
    pub name: Option<String>,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub crop_path: Option<String>,
}

/// Faces of an item, left to right.
pub fn asset_faces(conn: &Connection, root: &Path, asset_id: i64) -> Result<Vec<AssetFace>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT f.id, f.person_id, p.name, f.x, f.y, f.width, f.height, f.crop_key
             FROM faces f LEFT JOIN people p ON p.id = f.person_id
             WHERE f.asset_id = ?1 ORDER BY f.x",
        )
        .map_err(|e| format!("List faces: {e}"))?;
    let rows = stmt
        .query_map([asset_id], |row| {
            Ok(AssetFace {
                id: row.get(0)?,
                person_id: row.get(1)?,
                name: row.get(2)?,
                x: row.get(3)?,
                y: row.get(4)?,
                width: row.get(5)?,
                height: row.get(6)?,
                crop_path: row
                    .get::<_, Option<String>>(7)?
                    .map(|key| storage::path_string(&storage::resolve(root, &key))),
            })
        })
        .map_err(|e| format!("List faces: {e}"))?;
    rows.collect::<Result<_, _>>().map_err(|e| format!("List faces: {e}"))
}

// ---------------------------------------------------------------------------
// Privacy
// ---------------------------------------------------------------------------

const FACE_TABLES_CLEAR: &str = "
    DELETE FROM share_suggestions;
    DELETE FROM person_group_members;
    DELETE FROM face_rejections;
    DELETE FROM faces;
    DELETE FROM people;
    DELETE FROM asset_analysis WHERE kind = 'faces';
    DELETE FROM family_face_names;
    DELETE FROM family_state WHERE field = 'faces';
";

/// Deletes every face, person and face crop of the library.
pub fn delete_all(conn: &Connection, root: &Path) -> Result<(), String> {
    conn.execute_batch(FACE_TABLES_CLEAR).map_err(|e| format!("Delete face data: {e}"))?;
    match fs::remove_dir_all(root.join(CROPS_DIR)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Delete face crops: {e}")),
        _ => Ok(()),
    }
}

/// Removes face data from a database copy leaving this computer, including
/// from free pages (VACUUM).
pub fn strip_from_copy(path: &Path) -> Result<(), String> {
    let conn = Connection::open(path).map_err(|e| format!("Open snapshot: {e}"))?;
    conn.execute_batch(FACE_TABLES_CLEAR)
        .and_then(|_| conn.execute_batch("VACUUM"))
        .map_err(|e| format!("Remove face data from snapshot: {e}"))
}

#[cfg(test)]
mod eval;

#[cfg(test)]
mod tests;
