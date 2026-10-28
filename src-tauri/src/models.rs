//! Types exchanged with the frontend over Tauri IPC.

use serde::{Deserialize, Serialize};

/// Full asset details. Paths are absolute, resolved from library-relative keys.
#[derive(Serialize, Debug)]
pub struct AssetSummary {
    pub id: i64,
    pub media_type: String,
    pub format: Option<String>,
    pub original_path: String,
    /// Image the viewer should display: a generated preview for formats the
    /// webview cannot render (RAW, HEIC…), otherwise the original.
    pub display_path: String,
    pub file_name: String,
    pub file_size: Option<i64>,
    pub imported_at: Option<String>,
    pub thumb_path: Option<String>,
    pub thumb_version: i64,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub duration: Option<f64>,
    pub captured_at: Option<String>,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub lens_model: Option<String>,
    pub f_number: Option<f64>,
    pub exposure_time: Option<f64>,
    pub iso: Option<i64>,
    pub focal_length: Option<f64>,
    pub deleted_at: Option<String>,
    pub favorite: bool,
    pub hidden: bool,
    /// Clockwise quarter turns applied on top of the EXIF orientation.
    pub rotation: i64,
    pub title: Option<String>,
    pub caption: Option<String>,
    pub keywords: Vec<String>,
    /// True when the original lives outside the library (referenced import).
    pub is_referenced: bool,
    /// The original is only on storage targets (a local preview remains).
    pub offloaded: bool,
    /// The user asked to offload the original (pending until backed up).
    pub offload_requested: bool,
    /// Storage targets holding a copy of the original.
    pub copies: Vec<AssetCopy>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    /// Nearest named place (city) and its ISO country code.
    pub place_name: Option<String>,
    pub country_code: Option<String>,
    /// Family member who shared the item.
    pub added_by: Option<String>,
    /// The display image is on this computer (otherwise it is fetched first:
    /// an offloaded item without a preview).
    pub display_ready: bool,
}

#[derive(Serialize, Debug)]
pub struct AssetCopy {
    pub target_name: String,
    pub verified_at: Option<String>,
}

/// Lightweight row used to render grid tiles.
#[derive(Serialize, Debug)]
pub struct AssetTile {
    pub id: i64,
    pub file_name: String,
    pub media_type: String,
    pub thumb_path: Option<String>,
    /// Changes whenever the thumbnail files are regenerated (cache busting).
    pub thumb_version: i64,
    pub favorite: bool,
    pub duration: Option<f64>,
    pub offloaded: bool,
    /// At least one verified copy on a storage target.
    pub backed_up: bool,
}

/// A photo with GPS coordinates, for the map.
#[derive(Serialize, Debug, PartialEq)]
pub struct LocatedAsset {
    pub id: i64,
    pub latitude: f64,
    pub longitude: f64,
    pub thumb_path: Option<String>,
    pub thumb_version: i64,
    pub media_type: String,
    pub captured_at: Option<String>,
    pub place_name: Option<String>,
    pub country_code: Option<String>,
}

/// The base set of assets a view shows.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AssetScope {
    Library,
    Album { album_id: i64 },
    Favorites,
    Videos,
    Raw,
    Hidden,
    Deleted,
    Import { import_id: i64 },
    Person { person_id: i64 },
    Event { event_id: i64 },
    Trip { trip_id: i64 },
    /// Items of a family member (`family_members.id`).
    Member { member_id: i64 },
}

/// Additional filter from the "Filter By" menu.
#[derive(Deserialize, Debug, Clone, Copy, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum MediaFilter {
    #[default]
    All,
    Favorites,
    Photos,
    Videos,
    Offloaded,
    NotBackedUp,
}

/// A scope plus filter, full-text search and sort order.
#[derive(Deserialize, Debug, Clone)]
pub struct AssetQuery {
    pub scope: AssetScope,
    #[serde(default)]
    pub filter: MediaFilter,
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default)]
    pub newest_first: bool,
    /// Only these items (e.g. a group of photos picked on the map).
    #[serde(default)]
    pub only_ids: Option<Vec<i64>>,
    /// Items matching `search` by content (filled in by the backend).
    #[serde(skip)]
    pub content_matches: Option<Vec<i64>>,
}

impl AssetQuery {
    pub fn scope(scope: AssetScope) -> Self {
        Self {
            scope,
            filter: MediaFilter::All,
            search: None,
            newest_first: false,
            only_ids: None,
            content_matches: None,
        }
    }
}

/// Position of an asset within a query, with its previous and next assets.
#[derive(Serialize, Debug, PartialEq)]
pub struct AssetNeighbors {
    pub index: Option<i64>,
    pub previous: Option<i64>,
    pub next: Option<i64>,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Granularity {
    Year,
    Month,
    Day,
}

/// A thumbnail of a timeline group, for the hover preview of its card.
#[derive(Serialize, Debug, PartialEq)]
pub struct TimelineSample {
    pub thumb_path: String,
    pub thumb_version: i64,
}

/// A contiguous run of assets sharing a year, month or day.
#[derive(Serialize, Debug, PartialEq)]
pub struct TimelineGroup {
    /// `YYYY`, `YYYY-MM` or `YYYY-MM-DD` (empty when the date is unknown).
    pub key: String,
    pub count: i64,
    /// Index of the group's first asset within the query.
    pub start_index: i64,
    pub cover_path: Option<String>,
    pub cover_version: i64,
}

#[derive(Serialize, Debug)]
pub struct AlbumSummary {
    pub id: i64,
    pub name: String,
    pub asset_count: i64,
    pub created_at: Option<String>,
}

#[derive(Serialize, Debug)]
pub struct ImportSummary {
    pub id: i64,
    pub started_at: Option<String>,
    pub asset_count: i64,
    pub cover_path: Option<String>,
}

#[derive(Serialize)]
pub struct LibraryInit {
    pub path: String,
    pub asset_count: i64,
}

#[derive(Serialize)]
pub struct ScannedAsset {
    pub source_path: String,
    pub file_name: String,
    pub media_type: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub modified: Option<String>,
    pub preview_path: String,
}

#[derive(Serialize, Default)]
pub struct ScanTotals {
    pub files_scanned: u64,
    pub already_imported: u64,
    pub new_assets: u64,
}

#[derive(Serialize, Default)]
pub struct ImportScanResult {
    pub already_imported: Vec<ScannedAsset>,
    pub new_assets: Vec<ScannedAsset>,
    pub totals: ScanTotals,
}

#[derive(Serialize, Clone)]
pub struct ScanProgress {
    pub files_scanned: u64,
}

#[derive(Deserialize, Clone)]
pub struct ImportCandidate {
    pub source_path: String,
    pub sha256: String,
    pub media_type: String,
    /// Display name when it differs from the source file name (e.g. the
    /// original name of a file stored under an ID in another library).
    #[serde(default)]
    pub file_name: Option<String>,
}

/// Per-import choices made in the import view.
#[derive(Deserialize, Clone, Default)]
pub struct ImportOptions {
    /// Add every imported asset to this album.
    #[serde(default)]
    pub album_id: Option<i64>,
    /// Add each asset to an album named after its source folder.
    #[serde(default)]
    pub albums_from_folders: bool,
}

#[derive(Serialize, Clone)]
pub struct ImportProgress {
    pub import_id: u64,
    pub files_scanned: u64,
    pub files_imported: u64,
    pub duplicates_skipped: u64,
    pub errors: u64,
}

#[derive(Serialize, Clone)]
pub struct ImportStatus {
    pub import_id: u64,
    pub status: String,
    pub files_scanned: u64,
    pub files_imported: u64,
    pub duplicates_skipped: u64,
    pub errors: Vec<String>,
}

/// An asset whose thumbnail must be generated by the webview (e.g. video
/// poster frames).
#[derive(Serialize, Debug)]
pub struct ThumbnailRequest {
    pub id: i64,
    pub media_type: String,
    pub original_path: String,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DateAdjustment {
    /// Sets the capture date (RFC 3339).
    Set { value: String },
    /// Shifts capture dates by a number of seconds.
    Shift { seconds: i64 },
}

/// Progress of a long-running library task (export, thumbnail rebuild).
#[derive(Serialize, Clone)]
pub struct TaskProgress {
    pub task: String,
    pub done: u64,
    pub total: u64,
}

#[derive(Serialize, Debug, Default)]
pub struct TaskReport {
    pub succeeded: u64,
    /// Items intentionally not processed (e.g. already in the library).
    pub skipped: u64,
    pub failed: Vec<String>,
}
