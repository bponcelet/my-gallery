//! Library-relative storage keys.
//!
//! The database stores every file location as a key relative to the library root,
//! with `/` separators (e.g. `originals/ab/cd/<sha256>.jpg`). This keeps a library
//! portable across folders, drives and operating systems, and the same key doubles
//! as the object key on remote storage targets. Keys are resolved to absolute paths
//! only at the edges (filesystem access, values sent to the UI).

use std::{
    fs,
    path::{Path, PathBuf},
};

pub const ORIGINALS_DIR: &str = "originals";
pub const THUMBS_SMALL_DIR: &str = "thumbs-small";
pub const THUMBS_MEDIUM_DIR: &str = "thumbs-medium";
pub const PREVIEWS_DIR: &str = "previews";
pub const LOGS_DIR: &str = "logs";

const CONTENT_DIRS: [&str; 4] = [ORIGINALS_DIR, THUMBS_SMALL_DIR, THUMBS_MEDIUM_DIR, PREVIEWS_DIR];

/// Creates the library folder layout if it is missing.
pub fn ensure_layout(root: &Path) -> Result<(), String> {
    for dir in CONTENT_DIRS.iter().chain(std::iter::once(&LOGS_DIR)) {
        fs::create_dir_all(root.join(dir)).map_err(|e| format!("Create {dir}: {e}"))?;
    }
    Ok(())
}

fn sharded_key(dir: &str, sha256: &str, ext: &str) -> Result<String, String> {
    if sha256.len() < 4 || !sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("Invalid SHA-256: {sha256}"));
    }
    Ok(format!("{dir}/{}/{}/{sha256}.{ext}", &sha256[0..2], &sha256[2..4]))
}

pub fn original_key(sha256: &str, ext: &str) -> Result<String, String> {
    sharded_key(ORIGINALS_DIR, sha256, ext)
}

pub fn small_thumb_key(sha256: &str) -> Result<String, String> {
    sharded_key(THUMBS_SMALL_DIR, sha256, "jpg")
}

pub fn medium_thumb_key(sha256: &str) -> Result<String, String> {
    sharded_key(THUMBS_MEDIUM_DIR, sha256, "jpg")
}

pub fn preview_key(sha256: &str) -> Result<String, String> {
    sharded_key(PREVIEWS_DIR, sha256, "jpg")
}

/// Resolves a stored key to an absolute path. Absolute values (files referenced
/// outside the library) are returned unchanged.
pub fn resolve(root: &Path, key: &str) -> PathBuf {
    let path = Path::new(key);
    if path.is_absolute() {
        return path.to_path_buf();
    }
    key.split('/')
        .filter(|segment| !segment.is_empty())
        .fold(root.to_path_buf(), |acc, segment| acc.join(segment))
}

/// Resolves a key and makes sure its parent directory exists.
pub fn resolve_for_write(root: &Path, key: &str) -> Result<PathBuf, String> {
    let path = resolve(root, key);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Create {}: {e}", parent.display()))?;
    }
    Ok(path)
}

pub fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Converts a legacy absolute path (schema < 3) into a library-relative key.
///
/// Paths under `root` are stripped of it. Otherwise the last known content folder
/// segment is used, which also recovers paths left stale by a library move.
/// Anything else is kept as-is (normalized to `/`).
pub fn key_from_legacy_path(stored: &str, root: &Path) -> String {
    let normalized = stored.replace('\\', "/");
    let root = path_string(root).replace('\\', "/");
    let root = root.trim_end_matches('/');
    if !root.is_empty() {
        if let Some(rest) = normalized.strip_prefix(root) {
            if rest.starts_with('/') {
                return rest.trim_start_matches('/').to_string();
            }
        }
    }
    let segments: Vec<&str> = normalized.split('/').collect();
    if let Some(pos) = segments.iter().rposition(|s| CONTENT_DIRS.contains(s)) {
        return segments[pos..].join("/");
    }
    normalized
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "abcdef0123456789";

    #[test]
    fn builds_sharded_keys() {
        assert_eq!(original_key(SHA, "JPG").unwrap(), format!("originals/ab/cd/{SHA}.JPG"));
        assert_eq!(small_thumb_key(SHA).unwrap(), format!("thumbs-small/ab/cd/{SHA}.jpg"));
        assert!(original_key("../x", "jpg").is_err());
    }

    #[test]
    fn resolves_relative_and_absolute_keys() {
        let root = Path::new("/lib");
        assert_eq!(resolve(root, "originals/ab/cd/x.jpg"), Path::new("/lib/originals/ab/cd/x.jpg"));
        let absolute = std::env::temp_dir().join("photo.jpg");
        assert_eq!(resolve(root, &path_string(&absolute)), absolute);
    }

    #[test]
    fn converts_legacy_paths() {
        assert_eq!(
            key_from_legacy_path(r"C:\Users\me\lib\originals\ab\cd\x.jpg", Path::new(r"C:\Users\me\lib")),
            "originals/ab/cd/x.jpg"
        );
        assert_eq!(
            key_from_legacy_path("/old/place/thumbs-medium/ab/cd/x.jpg", Path::new("/new/place")),
            "thumbs-medium/ab/cd/x.jpg"
        );
        assert_eq!(key_from_legacy_path("/elsewhere/x.jpg", Path::new("/lib")), "/elsewhere/x.jpg");
    }
}
