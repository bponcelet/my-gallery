//! Content search: find photos by what they show, in any app language.
//!
//! Each item gets a CLIP image embedding in the background (analyzer
//! `content`). A search query is embedded by the multilingual text encoder
//! and compared with every stored embedding; the items that stand out from
//! the query's baseline are added to the text search results.

pub mod encoders;

use rusqlite::Connection;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crate::{
    analysis::{AnalysisItem, Analyzer},
    config::Settings,
    model_store::{self, ModelSpec},
};
use encoders::{dot, from_blob, to_blob, ImageEncoder, TextEncoder, EMBEDDING_DIM};

/// `asset_embeddings.model` of the CLIP ViT-B/32 embeddings.
pub const EMBEDDING_MODEL: &str = "clip-vit-b32";
/// Images are decoded at this size before CLIP's 224 px crop.
const IMAGE_EDGE: u32 = 512;
/// A match scores at least this much above the query's baseline (its 25th
/// percentile over the library); tuned on a real library.
const MARGIN: f32 = 0.05;
/// Below this many embeddings, percentiles mean little: a typical baseline is used.
const MIN_ITEMS_FOR_BASELINE: usize = 50;
const DEFAULT_BASELINE: f32 = 0.20;
/// While the library is being analyzed, the index is reloaded at most this often.
const INDEX_RELOAD_INTERVAL: Duration = Duration::from_secs(10);

pub const VISION_MODEL: ModelSpec = ModelSpec {
    id: "clip-vision",
    name: "CLIP image encoder (ViT-B/32, 8-bit)",
    feature: "search",
    file_name: "clip-vit-b32-vision-q8.onnx",
    url: "https://huggingface.co/Xenova/clip-vit-base-patch32/resolve/d15189d7028b43f1d3e65039190477f6af591c2a/onnx/vision_model_quantized.onnx",
    sha256: "583fd1110a514667812fee7d684952aaf82a99b959760c8d7dca7e0ab9839299",
    size: 89_117_001,
    license: "MIT",
    license_url: "https://github.com/openai/CLIP/blob/main/LICENSE",
};

pub const TEXT_MODEL: ModelSpec = ModelSpec {
    id: "clip-text-multilingual",
    name: "Multilingual text encoder (8-bit)",
    feature: "search",
    file_name: "clip-multilingual-text-q8.onnx",
    url: "https://huggingface.co/sentence-transformers/clip-ViT-B-32-multilingual-v1/resolve/58edf8cada9e398793dca955574a48cbb7f18be2/onnx/model_qint8_arm64.onnx",
    sha256: "3bed77e83926519660b5c0833cb3321cfde952331edec4f7d501c7d384b8a8a7",
    size: 135_336_307,
    license: "Apache 2.0",
    license_url: "https://www.apache.org/licenses/LICENSE-2.0",
};

pub const TOKENIZER: ModelSpec = ModelSpec {
    id: "clip-text-tokenizer",
    name: "Multilingual text tokenizer",
    feature: "search",
    file_name: "clip-multilingual-tokenizer.json",
    url: "https://huggingface.co/sentence-transformers/clip-ViT-B-32-multilingual-v1/resolve/58edf8cada9e398793dca955574a48cbb7f18be2/tokenizer.json",
    sha256: "5b4e1a8171c81dfd666ae40265b9530c6e0b3d53923fe8ac493dcc84229adf81",
    size: 1_961_847,
    license: "Apache 2.0",
    license_url: "https://www.apache.org/licenses/LICENSE-2.0",
};

pub const PROJECTION: ModelSpec = ModelSpec {
    id: "clip-text-projection",
    name: "Multilingual text projection",
    feature: "search",
    file_name: "clip-multilingual-projection.safetensors",
    url: "https://huggingface.co/sentence-transformers/clip-ViT-B-32-multilingual-v1/resolve/58edf8cada9e398793dca955574a48cbb7f18be2/2_Dense/model.safetensors",
    sha256: "d12568dc7300970a4d3dbb49068ad16cd89b99840b74b026f8e48071e9414f74",
    size: 1_572_984,
    license: "Apache 2.0",
    license_url: "https://www.apache.org/licenses/LICENSE-2.0",
};

const MODELS: [&ModelSpec; 4] = [&VISION_MODEL, &TEXT_MODEL, &TOKENIZER, &PROJECTION];

/// Content search is on and its models are downloaded.
pub fn ready(settings: &Settings, models_dir: &Path) -> bool {
    settings.content_search && MODELS.iter().all(|spec| model_store::is_installed(models_dir, spec))
}

// ---------------------------------------------------------------------------
// Encoders, loaded on first use
// ---------------------------------------------------------------------------

static IMAGE_ENCODER: Mutex<Option<Arc<ImageEncoder>>> = Mutex::new(None);
static TEXT_ENCODER: Mutex<Option<Arc<TextEncoder>>> = Mutex::new(None);
static QUERY_CACHE: Mutex<Option<HashMap<String, Arc<Vec<f32>>>>> = Mutex::new(None);

fn image_encoder(models_dir: &Path) -> Result<Arc<ImageEncoder>, String> {
    let mut encoder = IMAGE_ENCODER.lock().unwrap_or_else(|e| e.into_inner());
    if encoder.is_none() {
        *encoder = Some(Arc::new(ImageEncoder::load(&model_store::path(models_dir, &VISION_MODEL))?));
    }
    Ok(encoder.clone().expect("loaded above"))
}

fn text_encoder(models_dir: &Path) -> Result<Arc<TextEncoder>, String> {
    let mut encoder = TEXT_ENCODER.lock().unwrap_or_else(|e| e.into_inner());
    if encoder.is_none() {
        *encoder = Some(Arc::new(TextEncoder::load(
            &model_store::path(models_dir, &TEXT_MODEL),
            &model_store::path(models_dir, &TOKENIZER),
            &model_store::path(models_dir, &PROJECTION),
        )?));
    }
    Ok(encoder.clone().expect("loaded above"))
}

/// Releases the encoders (before their files are deleted).
pub fn unload() {
    *IMAGE_ENCODER.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *TEXT_ENCODER.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *QUERY_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Embedding of a text in the image space (e.g. event kind prompts).
pub fn embed_text(models_dir: &Path, text: &str) -> Result<Vec<f32>, String> {
    text_encoder(models_dir)?.embed(text)
}

fn query_embedding(models_dir: &Path, text: &str) -> Result<Arc<Vec<f32>>, String> {
    let key = text.trim().to_lowercase();
    if let Some(found) = QUERY_CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|c| c.get(&key)) {
        return Ok(found.clone());
    }
    let embedding = Arc::new(text_encoder(models_dir)?.embed(&key)?);
    let mut cache = QUERY_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    if cache.len() >= 64 {
        cache.clear();
    }
    cache.insert(key, embedding.clone());
    Ok(embedding)
}

// ---------------------------------------------------------------------------
// Analyzer
// ---------------------------------------------------------------------------

pub struct ContentAnalyzer {
    pub models_dir: PathBuf,
}

impl Analyzer for ContentAnalyzer {
    fn kind(&self) -> &'static str {
        "content"
    }

    fn version(&self) -> i64 {
        1
    }

    fn ready(&self, settings: &Settings) -> bool {
        ready(settings, &self.models_dir)
    }

    fn analyze(&self, conn: &Connection, root: &Path, item: &AnalysisItem) -> Result<(), String> {
        let image = item.image(root, IMAGE_EDGE)?;
        let embedding = image_encoder(&self.models_dir)?.embed(&image)?;
        store_embedding(conn, item.asset_id, &embedding)
    }
}

pub fn store_embedding(conn: &Connection, asset_id: i64, embedding: &[f32]) -> Result<(), String> {
    conn.execute(
        "INSERT OR REPLACE INTO asset_embeddings (asset_id, model, vector) VALUES (?1, ?2, ?3)",
        (asset_id, EMBEDDING_MODEL, to_blob(embedding)),
    )
    .map(|_| ())
    .map_err(|e| format!("Store embedding: {e}"))
}

// ---------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------

/// Every embedding of a library, kept in memory (1 KB per item as f16 on
/// disk, 2 KB as f32 here).
struct Index {
    root: PathBuf,
    signature: (i64, i64),
    loaded_at: Instant,
    ids: Vec<i64>,
    vectors: Vec<f32>,
}

static INDEX: Mutex<Option<Index>> = Mutex::new(None);

/// Changes whenever embeddings are added, replaced or removed.
fn signature(conn: &Connection) -> Result<(i64, i64), String> {
    conn.query_row(
        "SELECT COUNT(*), COALESCE(MAX(rowid), 0) FROM asset_embeddings WHERE model = ?1",
        [EMBEDDING_MODEL],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .map_err(|e| format!("Read embeddings: {e}"))
}

fn load_index(conn: &Connection, root: &Path, signature: (i64, i64)) -> Result<Index, String> {
    let mut stmt = conn
        .prepare("SELECT asset_id, vector FROM asset_embeddings WHERE model = ?1")
        .map_err(|e| format!("Read embeddings: {e}"))?;
    let rows = stmt
        .query_map([EMBEDDING_MODEL], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?)))
        .map_err(|e| format!("Read embeddings: {e}"))?;
    let mut index = Index {
        root: root.to_path_buf(),
        signature,
        loaded_at: Instant::now(),
        ids: Vec::new(),
        vectors: Vec::new(),
    };
    for row in rows {
        let (id, blob) = row.map_err(|e| format!("Read embeddings: {e}"))?;
        let vector = from_blob(&blob);
        if vector.len() == EMBEDDING_DIM {
            index.ids.push(id);
            index.vectors.extend(vector);
        }
    }
    Ok(index)
}

/// Items whose score stands out from the query's baseline.
fn select_matches(query: &[f32], ids: &[i64], vectors: &[f32]) -> Vec<i64> {
    let scores: Vec<f32> = vectors.chunks_exact(EMBEDDING_DIM).map(|vector| dot(query, vector)).collect();
    let baseline = if scores.len() >= MIN_ITEMS_FOR_BASELINE {
        let mut sorted = scores.clone();
        let quarter = sorted.len() / 4;
        *sorted.select_nth_unstable_by(quarter, |a, b| a.total_cmp(b)).1
    } else {
        DEFAULT_BASELINE
    };
    ids.iter()
        .zip(&scores)
        .filter(|(_, &score)| score - baseline >= MARGIN)
        .map(|(&id, _)| id)
        .collect()
}

/// Items matching `text` by content, or `None` when content search is off.
pub fn search(conn: &Connection, root: &Path, models_dir: &Path, settings: &Settings, text: &str) -> Result<Option<Vec<i64>>, String> {
    if text.trim().is_empty() || !ready(settings, models_dir) {
        return Ok(None);
    }
    let query = query_embedding(models_dir, text)?;
    let current = signature(conn)?;
    let mut index = INDEX.lock().unwrap_or_else(|e| e.into_inner());
    let stale = match index.as_ref() {
        Some(index) if index.root == root => {
            index.signature != current && index.loaded_at.elapsed() >= INDEX_RELOAD_INTERVAL
        }
        _ => true,
    };
    if stale {
        *index = Some(load_index(conn, root, current)?);
    }
    let index = index.as_ref().expect("loaded above");
    Ok(Some(select_matches(&query, &index.ids, &index.vectors)))
}

#[cfg(test)]
mod eval;

#[cfg(test)]
mod tests {
    use super::*;
    use encoders::normalize;

    /// Pseudo-random unit vector (random directions are nearly orthogonal).
    fn unit(seed: usize) -> Vec<f32> {
        let mut state = (seed as u64).wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let mut vector: Vec<f32> = (0..EMBEDDING_DIM)
            .map(|_| {
                state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                ((state >> 33) as f32 / (1u64 << 31) as f32) - 0.5
            })
            .collect();
        normalize(&mut vector);
        vector
    }

    /// Unit vector whose dot product with `query` is exactly `score`.
    fn at_score(query: &[f32], seed: usize, score: f32) -> Vec<f32> {
        let random = unit(seed);
        let along = dot(&random, query);
        let mut orthogonal: Vec<f32> = random.iter().zip(query).map(|(r, q)| r - along * q).collect();
        normalize(&mut orthogonal);
        let across = (1.0 - score * score).sqrt();
        query.iter().zip(&orthogonal).map(|(q, o)| score * q + across * o).collect()
    }

    #[test]
    fn matches_stand_out_from_the_baseline() {
        let query = unit(0);
        // 100 unrelated items around 0.20 (like real CLIP scores) and 3 matches.
        let mut ids = Vec::new();
        let mut vectors = Vec::new();
        for i in 0..100 {
            ids.push(i);
            vectors.extend(at_score(&query, i as usize + 1, 0.18 + (i % 10) as f32 * 0.004));
        }
        for i in 100..103 {
            ids.push(i);
            vectors.extend(at_score(&query, i as usize + 1, 0.27));
        }
        assert_eq!(select_matches(&query, &ids, &vectors), vec![100, 101, 102]);
        // Nothing is returned when nothing stands out.
        let background: Vec<f32> = vectors[..100 * EMBEDDING_DIM].to_vec();
        assert!(select_matches(&query, &ids[..100], &background).is_empty());
    }

    #[test]
    fn small_libraries_use_a_typical_baseline() {
        let query = unit(0);
        let close = at_score(&query, 1, 0.28);
        let far = at_score(&query, 2, 0.21);
        let vectors: Vec<f32> = close.iter().chain(&far).copied().collect();
        assert_eq!(select_matches(&query, &[7, 8], &vectors), vec![7]);
    }
}
