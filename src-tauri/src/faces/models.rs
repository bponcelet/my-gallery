//! Face detection (YuNet) and recognition (SFace) on ONNX Runtime, following
//! OpenCV's `FaceDetectorYN` and `FaceRecognizerSF`.

use image::{imageops::FilterType, DynamicImage, GenericImageView, RgbImage};
use ort::{
    session::{builder::GraphOptimizationLevel, Session},
    value::Tensor,
};
use std::{path::Path, sync::Mutex};

/// YuNet's fixed input size.
const DETECT_SIZE: u32 = 640;
const STRIDES: [usize; 3] = [8, 16, 32];
const NMS_IOU: f32 = 0.3;
pub const EMBEDDING_DIM: usize = 128;
const ALIGNED_SIZE: u32 = 112;
/// Landmark positions of an aligned 112×112 face (ArcFace template), in
/// YuNet's order: right eye, left eye, nose tip, right and left mouth corners.
const TEMPLATE: [(f32, f32); 5] = [
    (38.2946, 51.6963),
    (73.5318, 51.5014),
    (56.0252, 71.7366),
    (41.5493, 92.3655),
    (70.7299, 92.2041),
];

/// A detected face, in pixels of the analyzed image.
#[derive(Debug, Clone, PartialEq)]
pub struct Detection {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub landmarks: [(f32, f32); 5],
    pub score: f32,
}

impl Detection {
    fn iou(&self, other: &Detection) -> f32 {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = (self.x + self.width).min(other.x + other.width);
        let bottom = (self.y + self.height).min(other.y + other.height);
        let intersection = (right - left).max(0.0) * (bottom - top).max(0.0);
        let union = self.width * self.height + other.width * other.height - intersection;
        if union > 0.0 { intersection / union } else { 0.0 }
    }

    fn scaled(mut self, scale: f32, dx: f32, dy: f32) -> Self {
        self.x = self.x * scale + dx;
        self.y = self.y * scale + dy;
        self.width *= scale;
        self.height *= scale;
        for point in &mut self.landmarks {
            *point = (point.0 * scale + dx, point.1 * scale + dy);
        }
        self
    }
}

fn session(path: &Path) -> Result<Session, String> {
    let error = |e: &dyn std::fmt::Display| format!("Load {}: {e}", path.display());
    Session::builder()
        .map_err(|e| error(&e))?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(|e| error(&e))?
        .with_intra_threads(4)
        .map_err(|e| error(&e))?
        .commit_from_file(path)
        .map_err(|e| error(&e))
}

/// Keeps the best detections, dropping those overlapping a better one.
fn non_maximum_suppression(mut detections: Vec<Detection>) -> Vec<Detection> {
    detections.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Detection> = Vec::new();
    for detection in detections {
        if kept.iter().all(|k| k.iou(&detection) <= NMS_IOU) {
            kept.push(detection);
        }
    }
    kept
}

pub struct FaceDetector {
    session: Mutex<Session>,
}

impl FaceDetector {
    pub fn load(model: &Path) -> Result<Self, String> {
        Ok(Self { session: Mutex::new(session(model)?) })
    }

    /// Faces scoring at least `min_score`. The whole image is searched at
    /// 640 px, and large images also as 2×2 overlapping tiles at 1280 px so
    /// small faces in group photos are found.
    pub fn detect(&self, image: &DynamicImage, min_score: f32) -> Result<Vec<Detection>, String> {
        let (width, height) = image.dimensions();
        let mut found = self.detect_fitted(image, min_score)?;
        let long_edge = width.max(height);
        if long_edge > DETECT_SIZE * 3 / 2 {
            let scale = (2 * DETECT_SIZE) as f32 / long_edge as f32;
            let large = image.resize(2 * DETECT_SIZE, 2 * DETECT_SIZE, FilterType::Triangle);
            let (large_w, large_h) = large.dimensions();
            let origins = |size: u32| if size > DETECT_SIZE { vec![0, size - DETECT_SIZE] } else { vec![0] };
            for &left in &origins(large_w) {
                for &top in &origins(large_h) {
                    let tile = large.crop_imm(left, top, DETECT_SIZE.min(large_w), DETECT_SIZE.min(large_h));
                    for detection in self.detect_fitted(&tile, min_score)? {
                        found.push(detection.scaled(1.0 / scale, left as f32 / scale, top as f32 / scale));
                    }
                }
            }
        }
        Ok(non_maximum_suppression(found))
    }

    /// One pass at 640 px: the image is scaled to fit, padded bottom-right.
    fn detect_fitted(&self, image: &DynamicImage, min_score: f32) -> Result<Vec<Detection>, String> {
        let (width, height) = image.dimensions();
        let scale = DETECT_SIZE as f32 / width.max(height).max(1) as f32;
        let fitted = if scale < 1.0 {
            image.resize(DETECT_SIZE, DETECT_SIZE, FilterType::Triangle).to_rgb8()
        } else {
            image.to_rgb8()
        };
        let scale = if scale < 1.0 { fitted.width() as f32 / width as f32 } else { 1.0 };
        // BGR, 0–255, channel-first.
        let size = DETECT_SIZE as usize;
        let mut data = vec![0f32; 3 * size * size];
        for (x, y, pixel) in fitted.enumerate_pixels() {
            let index = y as usize * size + x as usize;
            data[index] = pixel.0[2] as f32;
            data[size * size + index] = pixel.0[1] as f32;
            data[2 * size * size + index] = pixel.0[0] as f32;
        }
        let input = Tensor::from_array(([1usize, 3, size, size], data)).map_err(|e| format!("Face tensor: {e}"))?;
        let mut session = self.session.lock().unwrap_or_else(|e| e.into_inner());
        let outputs = session
            .run(ort::inputs!["input" => input])
            .map_err(|e| format!("Detect faces: {e}"))?;
        let mut detections = Vec::new();
        for stride in STRIDES {
            let read = |name: &str| -> Result<Vec<f32>, String> {
                outputs[format!("{name}_{stride}").as_str()]
                    .try_extract_tensor::<f32>()
                    .map(|(_, values)| values.to_vec())
                    .map_err(|e| format!("Read {name}_{stride}: {e}"))
            };
            let (cls, obj, bbox, kps) = (read("cls")?, read("obj")?, read("bbox")?, read("kps")?);
            let cols = size / stride;
            let s = stride as f32;
            for index in 0..cls.len() {
                let score = (cls[index].clamp(0.0, 1.0) * obj[index].clamp(0.0, 1.0)).sqrt();
                if score < min_score {
                    continue;
                }
                let (col, row) = ((index % cols) as f32, (index / cols) as f32);
                let center_x = (col + bbox[index * 4]) * s;
                let center_y = (row + bbox[index * 4 + 1]) * s;
                let box_w = bbox[index * 4 + 2].exp() * s;
                let box_h = bbox[index * 4 + 3].exp() * s;
                let mut landmarks = [(0f32, 0f32); 5];
                for (n, point) in landmarks.iter_mut().enumerate() {
                    *point = ((kps[index * 10 + 2 * n] + col) * s, (kps[index * 10 + 2 * n + 1] + row) * s);
                }
                let detection = Detection {
                    x: center_x - box_w / 2.0,
                    y: center_y - box_h / 2.0,
                    width: box_w,
                    height: box_h,
                    landmarks,
                    score,
                };
                detections.push(detection.scaled(1.0 / scale, 0.0, 0.0));
            }
        }
        Ok(non_maximum_suppression(detections))
    }
}

/// Similarity transform (rotation, uniform scale, translation) that best maps
/// `from` onto `to` (least squares): returns `[a, b, tx, ty]` for
/// `x' = a·x − b·y + tx`, `y' = b·x + a·y + ty`.
pub fn similarity_transform(from: &[(f32, f32); 5], to: &[(f32, f32); 5]) -> [f32; 4] {
    let mean = |points: &[(f32, f32); 5]| {
        let (sx, sy) = points.iter().fold((0.0, 0.0), |acc, p| (acc.0 + p.0, acc.1 + p.1));
        (sx / 5.0, sy / 5.0)
    };
    let (from_mean, to_mean) = (mean(from), mean(to));
    let (mut dot, mut cross, mut variance) = (0f32, 0f32, 0f32);
    for (p, q) in from.iter().zip(to) {
        let (px, py) = (p.0 - from_mean.0, p.1 - from_mean.1);
        let (qx, qy) = (q.0 - to_mean.0, q.1 - to_mean.1);
        dot += px * qx + py * qy;
        cross += px * qy - py * qx;
        variance += px * px + py * py;
    }
    let (a, b) = if variance > 0.0 { (dot / variance, cross / variance) } else { (1.0, 0.0) };
    let tx = to_mean.0 - (a * from_mean.0 - b * from_mean.1);
    let ty = to_mean.1 - (b * from_mean.0 + a * from_mean.1);
    [a, b, tx, ty]
}

/// The face turned and scaled so its landmarks sit on the template (112×112).
pub fn align(image: &RgbImage, landmarks: &[(f32, f32); 5]) -> RgbImage {
    let [a, b, tx, ty] = similarity_transform(landmarks, &TEMPLATE);
    let det = a * a + b * b;
    let (width, height) = image.dimensions();
    let sample = |x: f32, y: f32, channel: usize| -> f32 {
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let pixel = |px: f32, py: f32| -> f32 {
            if px < 0.0 || py < 0.0 || px >= width as f32 || py >= height as f32 {
                0.0
            } else {
                image.get_pixel(px as u32, py as u32).0[channel] as f32
            }
        };
        pixel(x0, y0) * (1.0 - fx) * (1.0 - fy)
            + pixel(x0 + 1.0, y0) * fx * (1.0 - fy)
            + pixel(x0, y0 + 1.0) * (1.0 - fx) * fy
            + pixel(x0 + 1.0, y0 + 1.0) * fx * fy
    };
    RgbImage::from_fn(ALIGNED_SIZE, ALIGNED_SIZE, |u, v| {
        // Inverse transform: source point of each output pixel.
        let (dx, dy) = (u as f32 - tx, v as f32 - ty);
        let x = (a * dx + b * dy) / det;
        let y = (-b * dx + a * dy) / det;
        image::Rgb([0, 1, 2].map(|channel| sample(x, y, channel).round().clamp(0.0, 255.0) as u8))
    })
}

pub struct FaceRecognizer {
    session: Mutex<Session>,
}

impl FaceRecognizer {
    pub fn load(model: &Path) -> Result<Self, String> {
        Ok(Self { session: Mutex::new(session(model)?) })
    }

    /// Unit-length identity embedding of an aligned face.
    pub fn embed(&self, aligned: &RgbImage) -> Result<Vec<f32>, String> {
        let size = ALIGNED_SIZE as usize;
        // RGB, 0–255, channel-first (the model normalizes internally).
        let mut data = vec![0f32; 3 * size * size];
        for (x, y, pixel) in aligned.enumerate_pixels() {
            let index = y as usize * size + x as usize;
            for channel in 0..3 {
                data[channel * size * size + index] = pixel.0[channel] as f32;
            }
        }
        let input = Tensor::from_array(([1usize, 3, size, size], data)).map_err(|e| format!("Face tensor: {e}"))?;
        let mut session = self.session.lock().unwrap_or_else(|e| e.into_inner());
        let outputs = session
            .run(ort::inputs!["data" => input])
            .map_err(|e| format!("Recognize face: {e}"))?;
        let (_, values) = outputs["fc1"]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("Read face embedding: {e}"))?;
        let mut embedding = values.to_vec();
        if embedding.len() != EMBEDDING_DIM {
            return Err(format!("Unexpected face embedding size {}", embedding.len()));
        }
        crate::semantic::encoders::normalize(&mut embedding);
        Ok(embedding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similarity_transform_recovers_rotation_scale_and_shift() {
        // Template rotated by 30°, scaled by 2 and shifted.
        let (sin, cos) = 30f32.to_radians().sin_cos();
        let moved = TEMPLATE.map(|(x, y)| (2.0 * (cos * x - sin * y) + 15.0, 2.0 * (sin * x + cos * y) - 4.0));
        let [a, b, tx, ty] = similarity_transform(&moved, &TEMPLATE);
        for (p, q) in moved.iter().zip(TEMPLATE) {
            let mapped = (a * p.0 - b * p.1 + tx, b * p.0 + a * p.1 + ty);
            assert!((mapped.0 - q.0).abs() < 1e-3 && (mapped.1 - q.1).abs() < 1e-3, "{mapped:?} vs {q:?}");
        }
    }

    #[test]
    fn alignment_puts_landmarks_on_the_template() {
        // White dots at the landmarks of a face twice the template size.
        let landmarks = TEMPLATE.map(|(x, y)| (2.0 * x + 40.0, 2.0 * y + 20.0));
        let mut image = RgbImage::new(400, 300);
        for (x, y) in landmarks {
            for dx in -2..=2 {
                for dy in -2..=2 {
                    image.put_pixel((x as i32 + dx) as u32, (y as i32 + dy) as u32, image::Rgb([255, 255, 255]));
                }
            }
        }
        let aligned = align(&image, &landmarks);
        assert_eq!(aligned.dimensions(), (112, 112));
        for (x, y) in TEMPLATE {
            assert!(aligned.get_pixel(x.round() as u32, y.round() as u32).0[0] > 200, "landmark at {x},{y}");
        }
        assert_eq!(aligned.get_pixel(5, 5).0[0], 0);
    }

    #[test]
    fn overlapping_detections_are_merged() {
        let face = |x: f32, score: f32| Detection { x, y: 0.0, width: 100.0, height: 100.0, landmarks: [(0.0, 0.0); 5], score };
        let kept = non_maximum_suppression(vec![face(0.0, 0.9), face(10.0, 0.95), face(300.0, 0.92)]);
        assert_eq!(kept.iter().map(|d| d.x).collect::<Vec<_>>(), vec![10.0, 300.0]);
    }
}
