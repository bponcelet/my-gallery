//! Face pipeline check on real photos (not run by default):
//! `FACE_MODELS=<dir> FACE_PHOTOS=<library> FACE_OUT=<dir> cargo test --release faces::eval -- --ignored --nocapture`

use super::models::{align, FaceDetector, FaceRecognizer};
use crate::{media, semantic::encoders::dot};
use std::{path::PathBuf, time::Instant};

fn find(parent: &mut [usize], i: usize) -> usize {
    let mut root = i;
    while parent[root] != root {
        root = parent[root];
    }
    let mut node = i;
    while parent[node] != root {
        let next = parent[node];
        parent[node] = root;
        node = next;
    }
    root
}

#[test]
#[ignore]
fn faces_on_real_photos() {
    let models = PathBuf::from(std::env::var("FACE_MODELS").expect("FACE_MODELS"));
    let library = PathBuf::from(std::env::var("FACE_PHOTOS").expect("FACE_PHOTOS"));
    let out = PathBuf::from(std::env::var("FACE_OUT").expect("FACE_OUT"));
    std::fs::create_dir_all(&out).unwrap();
    let detector = FaceDetector::load(&models.join("face_detection_yunet_2023mar.onnx")).unwrap();
    let recognizer = FaceRecognizer::load(&models.join("face_recognition_sface_2021dec.onnx")).unwrap();
    let (mut photos, mut detect_ms, mut embed_ms) = (0u128, 0u128, 0u128);
    let mut faces: Vec<(String, Vec<f32>, f32, f32)> = Vec::new();
    for entry in walkdir::WalkDir::new(library.join("originals")).into_iter().flatten() {
        let path = entry.path();
        if !entry.file_type().is_file() || media::is_video(path) {
            continue;
        }
        let exif = media::read_exif(path).unwrap_or_default();
        let Ok(decoded) = media::decode_image(path, &exif, Some(1600)) else { continue };
        let image = media::fit_within(&decoded.image, 1600);
        photos += 1;
        let start = Instant::now();
        let detections = detector.detect(&image, 0.8).unwrap();
        detect_ms += start.elapsed().as_millis();
        let rgb = image.to_rgb8();
        for (n, d) in detections.iter().enumerate() {
            let start = Instant::now();
            let aligned = align(&rgb, &d.landmarks);
            let embedding = recognizer.embed(&aligned).unwrap();
            embed_ms += start.elapsed().as_millis();
            let name = format!("{}-{n}", &path.file_stem().unwrap().to_string_lossy()[..8]);
            aligned.save(out.join(format!("{name}.png"))).unwrap();
            faces.push((name, embedding, d.width.min(d.height), d.score));
        }
    }
    println!("{photos} photos, {} faces; detect {} ms/photo, embed {} ms/face", faces.len(), detect_ms / photos.max(1), embed_ms / (faces.len() as u128).max(1));
    let listing: Vec<String> = faces.iter().map(|f| format!("{}	{:.3}	{:.0}", f.0, f.3, f.2)).collect();
    std::fs::write(out.join("faces.tsv"), listing.join("
")).unwrap();
    let mut sizes: Vec<f32> = faces.iter().map(|f| f.2).collect();
    sizes.sort_by(|a, b| a.total_cmp(b));
    println!("face size px: min {:.0} p25 {:.0} median {:.0}", sizes[0], sizes[sizes.len() / 4], sizes[sizes.len() / 2]);
    for min_size in [0.0f32, 40.0, 60.0] {
        let kept: Vec<usize> = (0..faces.len()).filter(|&i| faces[i].2 >= min_size).collect();
        for threshold in [0.4f32, 0.45, 0.5, 0.55, 0.6] {
            let mut parent: Vec<usize> = (0..kept.len()).collect();
            for i in 0..kept.len() {
                for j in i + 1..kept.len() {
                    if dot(&faces[kept[i]].1, &faces[kept[j]].1) >= threshold {
                        let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                        parent[a] = b;
                    }
                }
            }
            let mut clusters: std::collections::HashMap<usize, Vec<usize>> = Default::default();
            for (i, &face) in kept.iter().enumerate() {
                let root = find(&mut parent, i);
                clusters.entry(root).or_default().push(face);
            }
            let mut list: Vec<Vec<usize>> = clusters.into_values().filter(|c| c.len() >= 3).collect();
            list.sort_by_key(|c| std::cmp::Reverse(c.len()));
            println!("min {min_size:>3} px, cosine >= {threshold}: {} faces, clusters >= 3: {:?}", kept.len(), list.iter().map(|c| c.len()).collect::<Vec<_>>());
            if min_size == 40.0 {
                let lines: Vec<String> = list.iter().map(|c| c.iter().map(|&i| faces[i].0.clone()).collect::<Vec<_>>().join(",")).collect();
                std::fs::write(out.join(format!("clusters-{threshold}.txt")), lines.join("\n")).unwrap();
            }
        }
    }
}
