//! CLIP encoders on ONNX Runtime: images with the OpenAI CLIP ViT-B/32 vision
//! model, text with the multilingual student model trained to land in the
//! same embedding space (mean pooling + a 768→512 projection).

use image::{imageops::FilterType, DynamicImage, GenericImageView};
use ort::{
    session::{builder::GraphOptimizationLevel, Session},
    value::Tensor,
};
use std::{fs, path::Path, sync::Mutex};
use tokenizers::{Tokenizer, TruncationParams};

pub const EMBEDDING_DIM: usize = 512;
const HIDDEN_DIM: usize = 768;
const IMAGE_SIZE: u32 = 224;
const MEAN: [f32; 3] = [0.481_454_66, 0.457_827_5, 0.408_210_73];
const STD: [f32; 3] = [0.268_629_54, 0.261_302_6, 0.275_777_1];
const MAX_TOKENS: usize = 128;

fn session(path: &Path) -> Result<Session, String> {
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 8);
    let error = |e: &dyn std::fmt::Display| format!("Load {}: {e}", path.display());
    Session::builder()
        .map_err(|e| error(&e))?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(|e| error(&e))?
        .with_intra_threads(threads)
        .map_err(|e| error(&e))?
        .commit_from_file(path)
        .map_err(|e| error(&e))
}

pub fn normalize(vector: &mut [f32]) {
    let norm = vector.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm > 0.0 {
        vector.iter_mut().for_each(|v| *v /= norm);
    }
}

pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// CLIP input: shortest edge resized to 224 (bicubic), center crop, then
/// normalized RGB in channel-first order.
pub fn preprocess(image: &DynamicImage) -> Vec<f32> {
    let (width, height) = image.dimensions();
    let scale = IMAGE_SIZE as f32 / width.min(height).max(1) as f32;
    let resized = image.resize_exact(
        ((width as f32 * scale).round() as u32).max(IMAGE_SIZE),
        ((height as f32 * scale).round() as u32).max(IMAGE_SIZE),
        FilterType::CatmullRom,
    );
    let (left, top) = ((resized.width() - IMAGE_SIZE) / 2, (resized.height() - IMAGE_SIZE) / 2);
    let rgb = resized.crop_imm(left, top, IMAGE_SIZE, IMAGE_SIZE).to_rgb8();
    let plane = (IMAGE_SIZE * IMAGE_SIZE) as usize;
    let mut data = vec![0f32; 3 * plane];
    for (index, pixel) in rgb.pixels().enumerate() {
        for channel in 0..3 {
            data[channel * plane + index] = (pixel.0[channel] as f32 / 255.0 - MEAN[channel]) / STD[channel];
        }
    }
    data
}

pub struct ImageEncoder {
    session: Mutex<Session>,
}

impl ImageEncoder {
    pub fn load(model: &Path) -> Result<Self, String> {
        Ok(Self { session: Mutex::new(session(model)?) })
    }

    /// Unit-length embedding of an image.
    pub fn embed(&self, image: &DynamicImage) -> Result<Vec<f32>, String> {
        let size = IMAGE_SIZE as usize;
        let input = Tensor::from_array(([1usize, 3, size, size], preprocess(image)))
            .map_err(|e| format!("Image tensor: {e}"))?;
        let mut session = self.session.lock().unwrap_or_else(|e| e.into_inner());
        let outputs = session
            .run(ort::inputs!["pixel_values" => input])
            .map_err(|e| format!("Encode image: {e}"))?;
        let (_, values) = outputs["image_embeds"]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("Read image embedding: {e}"))?;
        let mut embedding = values.to_vec();
        if embedding.len() != EMBEDDING_DIM {
            return Err(format!("Unexpected image embedding size {}", embedding.len()));
        }
        normalize(&mut embedding);
        Ok(embedding)
    }
}

pub struct TextEncoder {
    session: Mutex<Session>,
    tokenizer: Tokenizer,
    /// Row-major `[EMBEDDING_DIM][HIDDEN_DIM]` projection (no bias).
    projection: Vec<f32>,
}

impl TextEncoder {
    pub fn load(model: &Path, tokenizer: &Path, projection: &Path) -> Result<Self, String> {
        let mut tokenizer = Tokenizer::from_file(tokenizer).map_err(|e| format!("Load {}: {e}", tokenizer.display()))?;
        tokenizer
            .with_truncation(Some(TruncationParams { max_length: MAX_TOKENS, ..Default::default() }))
            .map_err(|e| format!("Configure tokenizer: {e}"))?;
        let (shape, projection_weights) = read_safetensor(projection, "linear.weight")?;
        if shape != [EMBEDDING_DIM, HIDDEN_DIM] {
            return Err(format!("Unexpected projection shape {shape:?}"));
        }
        Ok(Self { session: Mutex::new(session(model)?), tokenizer, projection: projection_weights })
    }

    /// Unit-length embedding of a text, in the image embedding space.
    pub fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
        let encoding = self.tokenizer.encode(text, true).map_err(|e| format!("Tokenize: {e}"))?;
        let ids: Vec<i64> = encoding.get_ids().iter().map(|&id| id as i64).collect();
        let mask: Vec<i64> = encoding.get_attention_mask().iter().map(|&m| m as i64).collect();
        let tokens = ids.len();
        let input_ids = Tensor::from_array(([1usize, tokens], ids)).map_err(|e| format!("Text tensor: {e}"))?;
        let attention = Tensor::from_array(([1usize, tokens], mask.clone())).map_err(|e| format!("Text tensor: {e}"))?;
        let mut session = self.session.lock().unwrap_or_else(|e| e.into_inner());
        let outputs = session
            .run(ort::inputs!["input_ids" => input_ids, "attention_mask" => attention])
            .map_err(|e| format!("Encode text: {e}"))?;
        let (_, hidden) = outputs["last_hidden_state"]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("Read text embedding: {e}"))?;
        if hidden.len() != tokens * HIDDEN_DIM {
            return Err(format!("Unexpected text output size {}", hidden.len()));
        }
        // Mean of the token vectors (padding excluded), then projection.
        let mut pooled = vec![0f32; HIDDEN_DIM];
        let mut count = 0f32;
        for (token, &keep) in mask.iter().enumerate() {
            if keep == 0 {
                continue;
            }
            count += 1.0;
            let row = &hidden[token * HIDDEN_DIM..(token + 1) * HIDDEN_DIM];
            pooled.iter_mut().zip(row).for_each(|(sum, value)| *sum += value);
        }
        pooled.iter_mut().for_each(|value| *value /= count.max(1.0));
        let mut embedding: Vec<f32> = self
            .projection
            .chunks_exact(HIDDEN_DIM)
            .map(|weights| dot(weights, &pooled))
            .collect();
        normalize(&mut embedding);
        Ok(embedding)
    }
}

/// Reads one F32 tensor from a `.safetensors` file: an 8-byte little-endian
/// header length, a JSON header, then the raw data.
fn read_safetensor(path: &Path, name: &str) -> Result<(Vec<usize>, Vec<f32>), String> {
    let bytes = fs::read(path).map_err(|e| format!("Read {}: {e}", path.display()))?;
    let invalid = || format!("Invalid tensor file {}", path.display());
    let header_len = u64::from_le_bytes(bytes.get(..8).ok_or_else(invalid)?.try_into().map_err(|_| invalid())?) as usize;
    let header: serde_json::Value =
        serde_json::from_slice(bytes.get(8..8 + header_len).ok_or_else(invalid)?).map_err(|_| invalid())?;
    let entry = header.get(name).ok_or_else(|| format!("{name} missing from {}", path.display()))?;
    if entry["dtype"] != "F32" {
        return Err(format!("{name} is not F32"));
    }
    let shape: Vec<usize> = serde_json::from_value(entry["shape"].clone()).map_err(|_| invalid())?;
    let offsets: [usize; 2] = serde_json::from_value(entry["data_offsets"].clone()).map_err(|_| invalid())?;
    let data = bytes
        .get(8 + header_len + offsets[0]..8 + header_len + offsets[1])
        .ok_or_else(invalid)?;
    if data.len() != shape.iter().product::<usize>() * 4 {
        return Err(invalid());
    }
    Ok((shape, data.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()))
}

/// Embeddings are stored as little-endian f16 (1 KB each).
pub fn to_blob(embedding: &[f32]) -> Vec<u8> {
    embedding.iter().flat_map(|&v| half::f16::from_f32(v).to_le_bytes()).collect()
}

pub fn from_blob(blob: &[u8]) -> Vec<f32> {
    blob.chunks_exact(2).map(|b| half::f16::from_le_bytes([b[0], b[1]]).to_f32()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preprocessing_crops_the_center_and_normalizes() {
        // Wide image: red on the sides, white in the middle third.
        let mut image = image::RgbImage::from_pixel(672, 224, image::Rgb([255, 0, 0]));
        for x in 224..448 {
            for y in 0..224 {
                image.put_pixel(x, y, image::Rgb([255, 255, 255]));
            }
        }
        let data = preprocess(&DynamicImage::ImageRgb8(image));
        assert_eq!(data.len(), 3 * 224 * 224);
        let white = [(1.0 - MEAN[0]) / STD[0], (1.0 - MEAN[1]) / STD[1], (1.0 - MEAN[2]) / STD[2]];
        let plane = 224 * 224;
        for channel in 0..3 {
            let center = data[channel * plane + 112 * 224 + 112];
            assert!((center - white[channel]).abs() < 1e-4, "channel {channel}: {center}");
        }
    }

    #[test]
    fn embeddings_round_trip_through_f16() {
        let mut embedding: Vec<f32> = (0..EMBEDDING_DIM).map(|i| (i as f32 * 0.37).sin()).collect();
        normalize(&mut embedding);
        let restored = from_blob(&to_blob(&embedding));
        assert_eq!(to_blob(&embedding).len(), EMBEDDING_DIM * 2);
        assert!(dot(&embedding, &restored) > 0.9999);
    }

    #[test]
    fn reads_safetensors() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let header = br#"{"linear.weight":{"dtype":"F32","shape":[2,3],"data_offsets":[0,24]}}"#;
        let mut bytes = (header.len() as u64).to_le_bytes().to_vec();
        bytes.extend_from_slice(header);
        for value in [1f32, 2.0, 3.0, 4.0, 5.0, 6.0] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        let path = dir.path().join("dense.safetensors");
        fs::write(&path, bytes).map_err(|e| e.to_string())?;
        let (shape, values) = read_safetensor(&path, "linear.weight")?;
        assert_eq!((shape, values), (vec![2, 3], vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]));
        assert!(read_safetensor(&path, "other").is_err());
        Ok(())
    }
}
