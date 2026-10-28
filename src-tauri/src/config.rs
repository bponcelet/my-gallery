//! Application configuration persisted in the OS app-data directory.

use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};
use tauri::Manager;

#[derive(Serialize, Deserialize, Default)]
pub struct AppConfig {
    pub library_path: Option<String>,
    #[serde(default)]
    pub settings: Settings,
}

/// User preferences (Preferences window and View menu).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Copy originals into the library on import; otherwise reference them in place.
    pub copy_files_on_import: bool,
    /// Days an asset stays in Recently Deleted before automatic removal.
    pub deleted_retention_days: i64,
    pub newest_first: bool,
    /// Crop thumbnails to squares instead of showing the whole image.
    pub square_thumbnails: bool,
    /// Minimum tile width in pixels (grid zoom).
    pub tile_size: u32,
    pub autoplay_videos: bool,
    /// `system`, or a language code (`en`, `fr`).
    pub language: String,
    /// Background analysis paused by the user.
    pub analysis_paused: bool,
    /// Keep analyzing on battery power (paused otherwise).
    pub analyze_on_battery: bool,
    /// Search photos by what they show (downloads the CLIP models).
    pub content_search: bool,
    /// Recognize faces and group them into People (biometric data, off by default).
    pub people: bool,
    /// Space for originals on this computer, in GB (0: no limit). Beyond it,
    /// the oldest originals with a copy on a storage location are offloaded.
    pub local_originals_gb: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            copy_files_on_import: true,
            deleted_retention_days: 30,
            newest_first: false,
            square_thumbnails: false,
            tile_size: 170,
            autoplay_videos: false,
            language: "system".into(),
            analysis_paused: false,
            analyze_on_battery: false,
            content_search: false,
            people: false,
            local_originals_gb: 0,
        }
    }
}

impl Settings {
    pub const MIN_TILE_SIZE: u32 = 80;
    pub const MAX_TILE_SIZE: u32 = 400;

    fn normalized(mut self) -> Self {
        self.deleted_retention_days = self.deleted_retention_days.clamp(1, 365);
        self.tile_size = self.tile_size.clamp(Self::MIN_TILE_SIZE, Self::MAX_TILE_SIZE);
        if !["system", "en", "fr"].contains(&self.language.as_str()) {
            self.language = "system".into();
        }
        self
    }
}

pub fn settings(app: &tauri::AppHandle) -> Result<Settings, String> {
    Ok(load(app)?.settings.normalized())
}

pub fn save_settings(app: &tauri::AppHandle, settings: Settings) -> Result<Settings, String> {
    let mut config = load(app)?;
    config.settings = settings.normalized();
    save(app, &config)?;
    Ok(config.settings)
}

fn app_data_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map_err(|e| format!("Resolve app data dir: {e}"))
}

pub fn default_library_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(app_data_dir(app)?.join("mygallery-library"))
}

/// Copies prepared for sharing (cleaned up after a few days).
pub fn share_cache_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_cache_dir()
        .map(|dir| dir.join("share"))
        .map_err(|e| format!("Resolve cache dir: {e}"))
}

/// Downloaded AI models (per computer, not per library).
pub fn models_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(app_data_dir(app)?.join("models"))
}

fn config_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(app_data_dir(app)?.join("mygallery-config.json"))
}

pub fn load(app: &tauri::AppHandle) -> Result<AppConfig, String> {
    let path = config_path(app)?;
    if !path.exists() {
        return Ok(AppConfig::default());
    }
    let data = fs::read_to_string(&path).map_err(|e| format!("Read config: {e}"))?;
    serde_json::from_str(&data).map_err(|e| format!("Parse config: {e}"))
}

pub fn save(app: &tauri::AppHandle, config: &AppConfig) -> Result<(), String> {
    let path = config_path(app)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Create config dir: {e}"))?;
    }
    let data = serde_json::to_string_pretty(config).map_err(|e| format!("Serialize config: {e}"))?;
    fs::write(path, data).map_err(|e| format!("Write config: {e}"))
}

/// The configured library root, or the default one.
pub fn library_root(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    match load(app)?.library_path {
        Some(path) => Ok(PathBuf::from(path)),
        None => default_library_path(app),
    }
}
