//! Event kinds on real photos (not run by default):
//! `SEMANTIC_MODELS=<dir> SEMANTIC_PHOTOS=<library> cargo test --release events::eval -- --ignored --nocapture`
//! Reads the library database read-only for capture dates.

use super::*;
use crate::{media, semantic::encoders::{ImageEncoder, TextEncoder}};
use rusqlite::OpenFlags;
use std::path::PathBuf;

#[test]
#[ignore]
fn kinds_of_real_events() {
    let models = PathBuf::from(std::env::var("SEMANTIC_MODELS").expect("SEMANTIC_MODELS"));
    let library = PathBuf::from(std::env::var("SEMANTIC_PHOTOS").expect("SEMANTIC_PHOTOS"));
    let vision = ImageEncoder::load(&models.join("clip/vision_model_quantized.onnx")).unwrap();
    let text = TextEncoder::load(
        &models.join("mclip/model_qint8_arm64.onnx"),
        &models.join("mclip/tokenizer.json"),
        &models.join("mclip/2_Dense/model.safetensors"),
    )
    .unwrap();
    let kinds: Vec<(&'static str, Vec<f32>)> =
        KINDS.iter().map(|(id, prompt)| (*id, text.embed(&format!("a photo of {prompt}")).unwrap())).collect();

    let conn = Connection::open_with_flags(library.join("library.sqlite"), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let mut items = Vec::new();
    let mut embeddings = HashMap::new();
    let mut stmt = conn
        .prepare("SELECT id, sha256, original_key, captured_at FROM assets WHERE deleted_at IS NULL AND hidden = 0 AND captured_at IS NOT NULL")
        .unwrap();
    let rows: Vec<(i64, String, String, String)> =
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().flatten().collect();
    for (id, _sha, key, captured_at) in rows {
        let path = storage::resolve(&library, &key);
        if !media::is_video(&path) {
            let exif = media::read_exif(&path).unwrap_or_default();
            if let Ok(decoded) = media::decode_image(&path, &exif, Some(512)) {
                embeddings.insert(id, vision.embed(&media::fit_within(&decoded.image, 512)).unwrap());
            }
        }
        items.push(Item { asset_id: id, time: parse_time(&captured_at).unwrap(), captured_at, location: None, place_id: None });
    }
    items.sort_by_key(|item| (item.time, item.asset_id));
    for group in segment(&items) {
        let built = build(&group, &items, &embeddings, &kinds);
        let vectors: Vec<&Vec<f32>> = built.asset_ids.iter().filter_map(|id| embeddings.get(id)).collect();
        let mean = mean_of(&vectors).unwrap();
        let mut scores: Vec<(f32, &str)> = kinds.iter().map(|(id, e)| (dot(&mean, e), *id)).collect();
        let average = scores.iter().map(|s| s.0).sum::<f32>() / scores.len() as f32;
        scores.sort_by(|a, b| b.0.total_cmp(&a.0));
        println!(
            "{} → {} ({} photos): kind {:?}; top {}",
            built.start_at, built.end_at, built.asset_ids.len(), built.kind,
            scores.iter().take(4).map(|(s, id)| format!("{id} +{:.3}", s - average)).collect::<Vec<_>>().join(", ")
        );
    }
}
