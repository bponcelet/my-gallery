//! Quality check on real photos (not run by default):
//! `SEMANTIC_MODELS=<dir> SEMANTIC_PHOTOS=<library> cargo test --release semantic::eval -- --ignored --nocapture`
//!
//! `<dir>` holds `clip/vision_model{,_quantized}.onnx` and `mclip/` (`model.onnx`,
//! `model_qint8_arm64.onnx`, `tokenizer.json`, `2_Dense/model.safetensors`)
//! from the Hugging Face repositories named in `semantic/mod.rs`; the full
//! precision files are only used for this comparison.

use super::encoders::{dot, ImageEncoder, TextEncoder};
use crate::media;
use std::{path::PathBuf, time::Instant};

const QUERIES: &[&str] = &[
    "beach", "plage", "komodo dragon", "dragon de komodo", "boat", "bateau", "sunset", "coucher de soleil",
    "food", "repas", "mountain", "volcan", "underwater", "sous l'eau", "monkey", "singe", "temple", "car",
    "people smiling", "document", "screenshot", "a dog",
    "un singe", "photo d'un singe", "a photo of a monkey", "cascade", "waterfall", "église", "church", "enfant", "child",
];

#[test]
#[ignore]
fn compare_model_variants_on_real_photos() {
    let models = PathBuf::from(std::env::var("SEMANTIC_MODELS").expect("SEMANTIC_MODELS"));
    let library = PathBuf::from(std::env::var("SEMANTIC_PHOTOS").expect("SEMANTIC_PHOTOS"));
    let vision_q = ImageEncoder::load(&models.join("clip/vision_model_quantized.onnx")).unwrap();
    let vision_f = ImageEncoder::load(&models.join("clip/vision_model.onnx")).unwrap();
    let text = |file: &str| {
        TextEncoder::load(&models.join("mclip").join(file), &models.join("mclip/tokenizer.json"), &models.join("mclip/2_Dense/model.safetensors")).unwrap()
    };
    let (text_q, text_f) = (text("model_qint8_arm64.onnx"), text("model.onnx"));

    let mut names = Vec::new();
    let (mut images_q, mut images_f) = (Vec::new(), Vec::new());
    let (mut decode_ms, mut quant_ms, mut full_ms, mut agreement) = (0u128, 0u128, 0u128, Vec::new());
    for entry in walkdir::WalkDir::new(library.join("originals")).into_iter().flatten() {
        let path = entry.path();
        if !entry.file_type().is_file() || media::is_video(path) {
            continue;
        }
        let start = Instant::now();
        let exif = media::read_exif(path).unwrap_or_default();
        let Ok(decoded) = media::decode_image(path, &exif, Some(512)) else { continue };
        let image = media::fit_within(&decoded.image, 512);
        decode_ms += start.elapsed().as_millis();
        let start = Instant::now();
        let q = vision_q.embed(&image).unwrap();
        quant_ms += start.elapsed().as_millis();
        let start = Instant::now();
        let f = vision_f.embed(&image).unwrap();
        full_ms += start.elapsed().as_millis();
        agreement.push(dot(&q, &f));
        names.push(path.file_stem().unwrap().to_string_lossy().to_string());
        images_q.push(q);
        images_f.push(f);
    }
    let n = names.len().max(1) as u128;
    agreement.sort_by(|a, b| a.total_cmp(b));
    println!(
        "{} photos; per photo: decode {} ms, quantized {} ms, full {} ms; quantized vs full cosine: min {:.3}, median {:.3}",
        names.len(), decode_ms / n, quant_ms / n, full_ms / n, agreement[0], agreement[agreement.len() / 2]
    );

    for query in QUERIES {
        let rank = |text: &TextEncoder, images: &Vec<Vec<f32>>| {
            let t = text.embed(query).unwrap();
            let mut scores: Vec<(f32, usize)> = images.iter().enumerate().map(|(i, e)| (dot(&t, e), i)).collect();
            scores.sort_by(|a, b| b.0.total_cmp(&a.0));
            scores
        };
        let quant = rank(&text_q, &images_q);
        let full = rank(&text_f, &images_f);
        let top = |scores: &[(f32, usize)]| scores.iter().take(5).map(|s| s.1).collect::<Vec<_>>();
        let overlap = top(&quant).iter().filter(|i| top(&full).contains(i)).count();
        let median = quant[quant.len() / 2].0;
        let mean = quant.iter().map(|s| s.0).sum::<f32>() / quant.len() as f32;
        let std = (quant.iter().map(|s| (s.0 - mean).powi(2)).sum::<f32>() / quant.len() as f32).sqrt();
        let z: Vec<String> = quant.iter().take(5).map(|s| format!("{:.1}", (s.0 - mean) / std)).collect();
        let above = |k: f32| quant.iter().filter(|s| (s.0 - mean) / std >= k).count();
        let _ = (z, above(0.0));
        let base = quant[quant.len() * 3 / 4].0;
        let margin = |m: f32| quant.iter().filter(|s| s.0 - base >= m).count();
        println!("{query:>20}: p25 {base:.3} top margin {:.3} | >=0.04: {} >=0.05: {} >=0.06: {}", quant[0].0 - base, margin(0.04), margin(0.05), margin(0.06));
        let cut = quant.iter().filter(|s| s.0 - base >= 0.05).count();
        let weakest: Vec<&str> = quant[cut.saturating_sub(5)..cut].iter().map(|s| names[s.1].as_str()).collect();
        let missed: Vec<&str> = quant[cut..cut + 5].iter().map(|s| names[s.1].as_str()).collect();
        println!("EDGE	{query}	{}	{}", weakest.join(","), missed.join(","));
        println!(
            "{query:>20}: quantized top {:.3} {:.3} {:.3} {:.3} {:.3} | median {median:.3} | full top {:.3} | top-5 overlap {overlap}/5 | {}",
            quant[0].0, quant[1].0, quant[2].0, quant[3].0, quant[4].0, full[0].0,
            quant.iter().take(3).map(|s| &names[s.1][..8]).collect::<Vec<_>>().join(" ")
        );
        let full_names: Vec<&str> = full.iter().take(5).map(|s| names[s.1].as_str()).collect();
        let quant_names: Vec<&str> = quant.iter().take(5).map(|s| names[s.1].as_str()).collect();
        println!("SHEET	{query}	{}	{}", quant_names.join(","), full_names.join(","));
    }
}
