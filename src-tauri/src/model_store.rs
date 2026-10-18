//! On-device AI models: a pinned catalog, downloads verified by size and
//! SHA-256, stored in the app data folder. Models are large (100–400 MB) and
//! belong to the computer, so they are neither bundled with the app nor kept
//! in the library.

use crate::{faces, semantic};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelSpec {
    pub id: &'static str,
    pub name: &'static str,
    /// Feature that needs the model (`search`, `faces`).
    pub feature: &'static str,
    pub file_name: &'static str,
    pub url: &'static str,
    /// Lowercase hex SHA-256 of the file.
    pub sha256: &'static str,
    pub size: u64,
    pub license: &'static str,
    pub license_url: &'static str,
}

/// Models the app can download, by feature.
pub const CATALOG: &[ModelSpec] = &[
    semantic::VISION_MODEL,
    semantic::TEXT_MODEL,
    semantic::TOKENIZER,
    semantic::PROJECTION,
    faces::DETECTOR_MODEL,
    faces::RECOGNIZER_MODEL,
];

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    pub feature: String,
    pub size: u64,
    pub license: String,
    pub license_url: String,
    pub installed: bool,
    pub downloading: bool,
}

#[derive(Serialize, Clone)]
pub struct ModelProgress {
    pub id: String,
    pub done: u64,
    pub total: u64,
}

/// Cancel flags of the downloads in progress, by model id.
#[derive(Default)]
pub struct ModelDownloads(Mutex<HashMap<String, Arc<AtomicBool>>>);

impl ModelDownloads {
    /// Registers a download; `None` if this model is already downloading.
    pub fn start(&self, id: &str) -> Option<Arc<AtomicBool>> {
        let mut downloads = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if downloads.contains_key(id) {
            return None;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        downloads.insert(id.to_string(), cancel.clone());
        Some(cancel)
    }

    pub fn finish(&self, id: &str) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    }

    pub fn cancel(&self, id: &str) {
        if let Some(cancel) = self.0.lock().unwrap_or_else(|e| e.into_inner()).get(id) {
            cancel.store(true, Ordering::SeqCst);
        }
    }

    fn is_downloading(&self, id: &str) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).contains_key(id)
    }
}

pub fn find(id: &str) -> Result<&'static ModelSpec, String> {
    CATALOG
        .iter()
        .find(|spec| spec.id == id)
        .ok_or_else(|| format!("Unknown model {id}"))
}

pub fn path(dir: &Path, spec: &ModelSpec) -> PathBuf {
    dir.join(spec.file_name)
}

/// Cheap check before each analysis run; the hash is verified on download.
pub fn is_installed(dir: &Path, spec: &ModelSpec) -> bool {
    fs::metadata(path(dir, spec)).is_ok_and(|meta| meta.len() == spec.size)
}

pub fn list(dir: &Path, catalog: &[ModelSpec], downloads: &ModelDownloads) -> Vec<ModelInfo> {
    catalog
        .iter()
        .map(|spec| ModelInfo {
            id: spec.id.into(),
            name: spec.name.into(),
            feature: spec.feature.into(),
            size: spec.size,
            license: spec.license.into(),
            license_url: spec.license_url.into(),
            installed: is_installed(dir, spec),
            downloading: downloads.is_downloading(spec.id),
        })
        .collect()
}

/// Downloads a model into `dir`. The file only appears under its final name
/// once its size and SHA-256 match the catalog.
pub fn download(
    dir: &Path,
    spec: &ModelSpec,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| format!("Create {}: {e}", dir.display()))?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .build()
        .into();
    let response = agent
        .get(spec.url)
        .call()
        .map_err(|e| format!("Download {}: {e}", spec.name))?;
    let mut body = response.into_body().into_reader();
    let partial = dir.join(format!("{}.part", spec.file_name));
    let result = (|| {
        let mut file = fs::File::create(&partial).map_err(|e| format!("Create {}: {e}", partial.display()))?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 256 * 1024];
        let (mut done, mut reported) = (0u64, 0u64);
        on_progress(0, spec.size);
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err("Download cancelled".to_string());
            }
            let read = body.read(&mut buffer).map_err(|e| format!("Download {}: {e}", spec.name))?;
            if read == 0 {
                break;
            }
            done += read as u64;
            if done > spec.size {
                return Err(format!("{} is larger than expected", spec.name));
            }
            hasher.update(&buffer[..read]);
            file.write_all(&buffer[..read]).map_err(|e| format!("Write {}: {e}", partial.display()))?;
            if done - reported >= 1024 * 1024 || done == spec.size {
                on_progress(done, spec.size);
                reported = done;
            }
        }
        file.sync_all().map_err(|e| format!("Write {}: {e}", partial.display()))?;
        if done != spec.size {
            return Err(format!("{} is incomplete ({done} of {} bytes)", spec.name, spec.size));
        }
        if format!("{:x}", hasher.finalize()) != spec.sha256.to_lowercase() {
            return Err(format!("{} failed its integrity check", spec.name));
        }
        Ok(())
    })();
    if let Err(err) = result {
        let _ = fs::remove_file(&partial);
        return Err(err);
    }
    let target = path(dir, spec);
    fs::rename(&partial, &target).map_err(|e| format!("Install {}: {e}", spec.name))?;
    Ok(target)
}

pub fn remove(dir: &Path, spec: &ModelSpec) -> Result<(), String> {
    match fs::remove_file(path(dir, spec)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Delete {}: {e}", spec.name)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media;
    use std::{io::BufRead, net::TcpListener, thread};
    use tempfile::tempdir;

    /// Serves `body` once over HTTP and returns the URL.
    fn serve_once(body: Vec<u8>) -> &'static str {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/model.onnx", listener.local_addr().unwrap());
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                line.clear();
            }
            let mut stream = stream;
            let header = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&body);
        });
        Box::leak(url.into_boxed_str())
    }

    fn spec(url: &'static str, body: &[u8]) -> ModelSpec {
        ModelSpec {
            id: "test",
            name: "Test model",
            feature: "search",
            file_name: "test.onnx",
            url,
            sha256: Box::leak(media::sha256_bytes(body).into_boxed_str()),
            size: body.len() as u64,
            license: "MIT",
            license_url: "https://opensource.org/license/mit",
        }
    }

    #[test]
    fn downloads_and_verifies_models() -> Result<(), String> {
        let dir = tempdir().map_err(|e| e.to_string())?;
        let body: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        let spec = spec(serve_once(body.clone()), &body);
        assert!(!is_installed(dir.path(), &spec));

        let mut progress = Vec::new();
        let path = download(dir.path(), &spec, &AtomicBool::new(false), |done, total| progress.push((done, total)))?;
        assert_eq!(fs::read(&path).map_err(|e| e.to_string())?, body);
        assert!(is_installed(dir.path(), &spec));
        assert_eq!(progress.first(), Some(&(0, 3_000_000)));
        assert_eq!(progress.last(), Some(&(3_000_000, 3_000_000)));

        let downloads = ModelDownloads::default();
        let listed = list(dir.path(), &[spec], &downloads);
        assert!(listed[0].installed && !listed[0].downloading);
        remove(dir.path(), &spec)?;
        assert!(!is_installed(dir.path(), &spec));
        Ok(())
    }

    #[test]
    fn rejects_files_that_do_not_match() -> Result<(), String> {
        let dir = tempdir().map_err(|e| e.to_string())?;
        let expected = b"the real model".to_vec();
        let tampered = b"another model!".to_vec();
        let spec = spec(serve_once(tampered), &expected);
        let err = download(dir.path(), &spec, &AtomicBool::new(false), |_, _| {}).unwrap_err();
        assert!(err.contains("integrity"), "{err}");
        assert_eq!(fs::read_dir(dir.path()).map_err(|e| e.to_string())?.count(), 0, "nothing is left behind");
        Ok(())
    }

    #[test]
    fn cancelled_downloads_leave_nothing() -> Result<(), String> {
        let dir = tempdir().map_err(|e| e.to_string())?;
        let body = vec![7u8; 1000];
        let spec = spec(serve_once(body.clone()), &body);
        let err = download(dir.path(), &spec, &AtomicBool::new(true), |_, _| {}).unwrap_err();
        assert!(err.contains("cancelled"), "{err}");
        assert!(!is_installed(dir.path(), &spec));
        assert_eq!(fs::read_dir(dir.path()).map_err(|e| e.to_string())?.count(), 0);

        let downloads = ModelDownloads::default();
        assert!(downloads.start("test").is_some());
        assert!(downloads.start("test").is_none(), "one download per model");
        downloads.finish("test");
        assert!(downloads.start("test").is_some());
        Ok(())
    }
}
