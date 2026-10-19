//! Import from an Apple Photos library (`*.photoslibrary`).
//!
//! Photos 5+ (macOS 10.15 and later) keeps originals in `originals/<X>/<UUID>.<ext>`
//! and its catalog in `database/Photos.sqlite`, a Core Data store. The schema
//! changes between macOS versions (table and join-table names), so it is
//! inspected rather than assumed. The database is read from a temporary copy:
//! the Photos library itself is never modified. Libraries without a readable
//! catalog fall back to importing the files of `originals/` or `Masters/`.

use chrono::{DateTime, FixedOffset, Local, Utc};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

#[cfg(test)]
use crate::models::TaskReport;
use crate::{
    albums, assets,
    db::{self, table_columns},
    import::{import_one, ImportContext, ImportOutcome},
    media,
    models::ImportCandidate,
};

/// Seconds between 1970-01-01 and the Core Data epoch (2001-01-01 UTC).
const CORE_DATA_EPOCH: f64 = 978_307_200.0;
/// Regular user album (`ZGENERICALBUM.ZKIND`).
const ALBUM_KIND_REGULAR: i64 = 2;
/// Folder of albums.
const ALBUM_KIND_FOLDER: i64 = 4000;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PhotosAsset {
    pub path: PathBuf,
    pub file_name: String,
    pub media_type: &'static str,
    /// RFC 3339, in the time zone the photo was taken in when known.
    pub created_at: Option<String>,
    pub favorite: bool,
    pub hidden: bool,
    pub trashed: bool,
    pub title: Option<String>,
    pub caption: Option<String>,
    pub keywords: Vec<String>,
    /// Album names, folders included ("Trips / Italy").
    pub albums: Vec<String>,
    /// False when the original is not on disk (iCloud "Optimize Mac Storage").
    pub available: bool,
    /// Location from Photos (includes locations set or corrected in Photos).
    pub location: Option<(f64, f64)>,
}

#[derive(Debug, Default)]
pub struct PhotosLibrary {
    pub name: String,
    pub assets: Vec<PhotosAsset>,
    /// False when only the files could be read (no catalog).
    pub has_metadata: bool,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct PhotosLibrarySummary {
    pub name: String,
    pub photos: u64,
    pub videos: u64,
    pub albums: u64,
    pub favorites: u64,
    pub hidden: u64,
    /// In Apple's Recently Deleted: never imported.
    pub trashed: u64,
    /// Only in iCloud: cannot be imported from this copy of the library.
    pub unavailable: u64,
    pub has_metadata: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
pub struct PhotosImportOptions {
    /// Import hidden items (as hidden); otherwise skip them.
    pub include_hidden: bool,
    /// Recreate albums.
    pub albums: bool,
}

impl PhotosLibrary {
    /// Items that would be imported with `options` (on disk, not trashed).
    fn importable(&self, options: &PhotosImportOptions) -> impl Iterator<Item = &PhotosAsset> {
        let include_hidden = options.include_hidden;
        self.assets
            .iter()
            .filter(move |a| a.available && !a.trashed && (include_hidden || !a.hidden))
    }

    pub fn summary(&self) -> PhotosLibrarySummary {
        let live: Vec<&PhotosAsset> = self.assets.iter().filter(|a| !a.trashed).collect();
        let albums: HashSet<&str> = live.iter().flat_map(|a| a.albums.iter().map(String::as_str)).collect();
        let count = |predicate: &dyn Fn(&PhotosAsset) -> bool| live.iter().filter(|a| predicate(a)).count() as u64;
        PhotosLibrarySummary {
            name: self.name.clone(),
            photos: count(&|a| a.available && a.media_type == "image"),
            videos: count(&|a| a.available && a.media_type == "video"),
            albums: albums.len() as u64,
            favorites: count(&|a| a.favorite),
            hidden: count(&|a| a.available && a.hidden),
            trashed: (self.assets.len() - live.len()) as u64,
            unavailable: count(&|a| !a.available),
            has_metadata: self.has_metadata,
        }
    }
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

fn core_data_date(seconds: f64, offset_seconds: Option<i64>) -> Option<String> {
    let utc = DateTime::<Utc>::from_timestamp((seconds + CORE_DATA_EPOCH).floor() as i64, 0)?;
    let zoned = offset_seconds
        .and_then(|offset| FixedOffset::east_opt(offset as i32))
        .map(|zone| utc.with_timezone(&zone).to_rfc3339())
        .unwrap_or_else(|| utc.with_timezone(&Local).to_rfc3339());
    Some(zoned)
}

/// Copies the catalog (with its WAL files) to a temporary folder so the
/// Photos library is never opened for writing or locked.
struct CatalogCopy {
    dir: PathBuf,
}

impl CatalogCopy {
    fn new(database: &Path) -> Result<Self, String> {
        let dir = std::env::temp_dir().join(format!("mygallery-photos-{}", db::new_uuid()));
        fs::create_dir_all(&dir).map_err(|e| format!("Create temporary folder: {e}"))?;
        let copy = Self { dir };
        for suffix in ["", "-wal", "-shm"] {
            let source = PathBuf::from(format!("{}{suffix}", database.display()));
            if source.is_file() {
                fs::copy(&source, copy.dir.join(format!("Photos.sqlite{suffix}")))
                    .map_err(|e| format!("Copy the Photos catalog: {e}"))?;
            }
        }
        Ok(copy)
    }

    fn open(&self) -> Result<Connection, String> {
        Connection::open_with_flags(self.dir.join("Photos.sqlite"), OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|e| format!("Open the Photos catalog: {e}"))
    }
}

impl Drop for CatalogCopy {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn tables(conn: &Connection) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .map_err(|e| format!("Read catalog tables: {e}"))?;
    let rows = stmt
        .query_map([], |row| row.get(0))
        .map_err(|e| format!("Read catalog tables: {e}"))?;
    rows.collect::<Result<_, _>>()
        .map_err(|e| format!("Read catalog tables: {e}"))
}

/// Finds a Core Data join table `Z_<n><SUFFIX>` with two columns matching
/// `left_suffix` and `right_suffix`; returns (table, left column, right column).
fn find_join(
    conn: &Connection,
    all_tables: &[String],
    table_suffix: &str,
    left_suffix: &str,
    right_suffix: &str,
) -> Result<Option<(String, String, String)>, String> {
    let is_join_name = |name: &str| {
        name.strip_prefix("Z_")
            .and_then(|rest| rest.strip_suffix(table_suffix))
            .is_some_and(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
    };
    for table in all_tables.iter().filter(|t| is_join_name(t)) {
        let columns = table_columns(conn, table)?;
        let pick = |suffix: &str| {
            columns
                .iter()
                .find(|c| c.starts_with("Z_") && !c.starts_with("Z_FOK") && c.ends_with(suffix))
                .cloned()
        };
        if let (Some(left), Some(right)) = (pick(left_suffix), pick(right_suffix)) {
            return Ok(Some((table.clone(), left, right)));
        }
    }
    Ok(None)
}

fn optional_column(columns: &HashSet<String>, alias: &str, column: &str) -> String {
    if columns.contains(column) {
        format!("{alias}.{column}")
    } else {
        "NULL".into()
    }
}

/// Album display names (folders joined with " / ") by album primary key.
fn album_names(conn: &Connection) -> Result<HashMap<i64, String>, String> {
    let columns = table_columns(conn, "ZGENERICALBUM")?;
    let parent = optional_column(&columns, "g", "ZPARENTFOLDER");
    let trashed = optional_column(&columns, "g", "ZTRASHEDSTATE");
    let mut stmt = conn
        .prepare(&format!("SELECT g.Z_PK, g.ZTITLE, g.ZKIND, {parent}, COALESCE({trashed}, 0) FROM ZGENERICALBUM g"))
        .map_err(|e| format!("Read albums: {e}"))?;
    struct AlbumRow {
        title: Option<String>,
        kind: i64,
        parent: Option<i64>,
        trashed: bool,
    }
    let rows: HashMap<i64, AlbumRow> = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                AlbumRow {
                    title: row
                        .get::<_, Option<String>>(1)?
                        .map(|t| t.trim().to_string())
                        .filter(|t| !t.is_empty()),
                    kind: row.get(2)?,
                    parent: row.get(3)?,
                    trashed: row.get::<_, i64>(4)? != 0,
                },
            ))
        })
        .map_err(|e| format!("Read albums: {e}"))?
        .collect::<Result<_, _>>()
        .map_err(|e| format!("Read albums: {e}"))?;

    let mut names = HashMap::new();
    for (id, album) in &rows {
        let Some(title) = &album.title else { continue };
        if album.kind != ALBUM_KIND_REGULAR || album.trashed {
            continue;
        }
        let mut parts = vec![title.clone()];
        let mut current = album.parent;
        // Bounded walk up the folder tree (guards against cycles).
        for _ in 0..16 {
            let Some(folder) = current.and_then(|pk| rows.get(&pk)) else { break };
            if folder.kind == ALBUM_KIND_FOLDER {
                if let Some(name) = &folder.title {
                    parts.push(name.clone());
                }
            }
            current = folder.parent;
        }
        parts.reverse();
        names.insert(*id, parts.join(" / "));
    }
    Ok(names)
}

fn read_catalog(library: &Path, conn: &Connection) -> Result<Vec<PhotosAsset>, String> {
    let all_tables = tables(conn)?;
    let asset_table = ["ZASSET", "ZGENERICASSET"]
        .into_iter()
        .find(|t| all_tables.iter().any(|name| name == t))
        .ok_or("Unsupported Photos library version (no asset table)")?;
    let asset_columns = table_columns(conn, asset_table)?;
    let has_attributes = all_tables.iter().any(|t| t == "ZADDITIONALASSETATTRIBUTES");
    let attribute_columns = if has_attributes {
        table_columns(conn, "ZADDITIONALASSETATTRIBUTES")?
    } else {
        HashSet::new()
    };
    let has_descriptions = all_tables.iter().any(|t| t == "ZASSETDESCRIPTION")
        && attribute_columns.contains("ZASSETDESCRIPTION");

    let a = |column: &str| optional_column(&asset_columns, "a", column);
    let aa = |column: &str| optional_column(&attribute_columns, "aa", column);
    let sql = format!(
        "SELECT a.Z_PK, {dir}, a.ZFILENAME, {created}, {favorite}, {hidden}, {trashed}, {kind},
                {attributes_pk}, {original_name}, {title}, {offset}, {caption}, {latitude}, {longitude}
         FROM {asset_table} a
         {attributes_join}
         {description_join}",
        dir = a("ZDIRECTORY"),
        created = a("ZDATECREATED"),
        favorite = a("ZFAVORITE"),
        hidden = a("ZHIDDEN"),
        trashed = a("ZTRASHEDSTATE"),
        kind = a("ZKIND"),
        latitude = a("ZLATITUDE"),
        longitude = a("ZLONGITUDE"),
        attributes_pk = if has_attributes { "aa.Z_PK" } else { "NULL" },
        original_name = aa("ZORIGINALFILENAME"),
        title = aa("ZTITLE"),
        offset = aa("ZTIMEZONEOFFSET"),
        caption = if has_descriptions { "d.ZLONGDESCRIPTION" } else { "NULL" },
        attributes_join = if has_attributes {
            "LEFT JOIN ZADDITIONALASSETATTRIBUTES aa ON aa.ZASSET = a.Z_PK"
        } else {
            ""
        },
        description_join = if has_descriptions {
            "LEFT JOIN ZASSETDESCRIPTION d ON d.Z_PK = aa.ZASSETDESCRIPTION"
        } else {
            ""
        },
    );

    // Keywords by attributes primary key.
    let mut keywords: HashMap<i64, Vec<String>> = HashMap::new();
    if all_tables.iter().any(|t| t == "ZKEYWORD") {
        if let Some((join, attributes, keyword)) = find_join(conn, &all_tables, "KEYWORDS", "ASSETATTRIBUTES", "KEYWORDS")? {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT j.{attributes}, k.ZTITLE FROM {join} j JOIN ZKEYWORD k ON k.Z_PK = j.{keyword}"
                ))
                .map_err(|e| format!("Read keywords: {e}"))?;
            let rows = stmt
                .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?)))
                .map_err(|e| format!("Read keywords: {e}"))?;
            for row in rows {
                let (attributes_pk, name) = row.map_err(|e| format!("Read keyword: {e}"))?;
                if let Some(name) = name.filter(|n| !n.trim().is_empty()) {
                    keywords.entry(attributes_pk).or_default().push(name.trim().to_string());
                }
            }
        }
    }

    // Album names by asset primary key.
    let mut asset_albums: HashMap<i64, Vec<String>> = HashMap::new();
    if all_tables.iter().any(|t| t == "ZGENERICALBUM") {
        let names = album_names(conn)?;
        if let Some((join, album, asset)) = find_join(conn, &all_tables, "ASSETS", "ALBUMS", "ASSETS")? {
            let mut stmt = conn
                .prepare(&format!("SELECT {asset}, {album} FROM {join}"))
                .map_err(|e| format!("Read album contents: {e}"))?;
            let rows = stmt
                .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))
                .map_err(|e| format!("Read album contents: {e}"))?;
            for row in rows {
                let (asset_pk, album_pk) = row.map_err(|e| format!("Read album item: {e}"))?;
                if let Some(name) = names.get(&album_pk) {
                    asset_albums.entry(asset_pk).or_default().push(name.clone());
                }
            }
        }
    }

    let originals = library.join("originals");
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("Read assets: {e}"))?;
    let mut rows = stmt.query([]).map_err(|e| format!("Read assets: {e}"))?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().map_err(|e| format!("Read asset: {e}"))? {
        let read = |e: rusqlite::Error| format!("Read asset: {e}");
        let pk: i64 = row.get(0).map_err(read)?;
        let Some(stored_name) = row.get::<_, Option<String>>(2).map_err(read)? else {
            continue;
        };
        let directory: Option<String> = row.get(1).map_err(read)?;
        let path = match directory.as_deref().filter(|d| !d.is_empty()) {
            Some(dir) => originals.join(dir).join(&stored_name),
            None => originals.join(&stored_name),
        };
        let attributes_pk: Option<i64> = row.get(8).map_err(read)?;
        let kind: Option<i64> = row.get(7).map_err(read)?;
        let text = |index: usize| -> Result<Option<String>, String> {
            Ok(row
                .get::<_, Option<String>>(index)
                .map_err(read)?
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()))
        };
        let mut file_name = text(9)?.unwrap_or_else(|| stored_name.clone());
        // Keep the real extension when Photos converted the file.
        if !same_format(&file_name, &stored_name) {
            if let Some(ext) = Path::new(&stored_name).extension().and_then(|e| e.to_str()) {
                file_name = format!(
                    "{}.{ext}",
                    Path::new(&file_name).file_stem().and_then(|s| s.to_str()).unwrap_or(&file_name)
                );
            }
        }
        result.push(PhotosAsset {
            available: path.is_file(),
            media_type: if kind == Some(1) || media::is_video(&path) { "video" } else { "image" },
            created_at: row
                .get::<_, Option<f64>>(3)
                .map_err(read)?
                .and_then(|seconds| core_data_date(seconds, row.get::<_, Option<i64>>(11).ok().flatten())),
            favorite: row.get::<_, Option<i64>>(4).map_err(read)?.unwrap_or(0) != 0,
            hidden: row.get::<_, Option<i64>>(5).map_err(read)?.unwrap_or(0) != 0,
            trashed: row.get::<_, Option<i64>>(6).map_err(read)?.unwrap_or(0) != 0,
            title: text(10)?,
            caption: text(12)?,
            keywords: attributes_pk.and_then(|pk| keywords.remove(&pk)).unwrap_or_default(),
            albums: asset_albums.remove(&pk).unwrap_or_default(),
            location: valid_location(row.get(13).map_err(read)?, row.get(14).map_err(read)?),
            file_name,
            path,
        });
    }
    Ok(result)
}

/// Photos stores -180 when the location is unknown.
fn valid_location(latitude: Option<f64>, longitude: Option<f64>) -> Option<(f64, f64)> {
    let (latitude, longitude) = latitude.zip(longitude)?;
    let valid = latitude.abs() <= 90.0 && longitude.abs() <= 180.0 && !(latitude == 0.0 && longitude == 0.0);
    valid.then_some((latitude, longitude))
}

/// True when both names have the same file format (`JPG` and `jpeg` match).
fn same_format(a: &str, b: &str) -> bool {
    let normalized = |name: &str| {
        media::extension_lowercase(Path::new(name)).map(|ext| if ext == "jpeg" { "jpg".to_string() } else { ext })
    };
    normalized(a) == normalized(b)
}

/// Files of a library without a readable catalog (older Photos versions).
fn read_files(library: &Path) -> Vec<PhotosAsset> {
    ["originals", "Masters"]
        .iter()
        .map(|dir| library.join(dir))
        .filter(|dir| dir.is_dir())
        .flat_map(|dir| WalkDir::new(dir).into_iter().filter_map(Result::ok))
        .filter(|entry| entry.file_type().is_file() && media::is_supported(entry.path()))
        .map(|entry| PhotosAsset {
            path: entry.path().to_path_buf(),
            file_name: entry.file_name().to_string_lossy().into_owned(),
            media_type: media::media_type_from_path(entry.path()),
            available: true,
            ..Default::default()
        })
        .collect()
}

pub fn read(library: &Path) -> Result<PhotosLibrary, String> {
    if !library.is_dir() {
        return Err(format!("{} is not a Photos library", library.display()));
    }
    let name = library
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or("Photos Library")
        .to_string();
    let database = library.join("database").join("Photos.sqlite");
    if database.is_file() {
        let copy = CatalogCopy::new(&database)?;
        match copy.open().and_then(|conn| read_catalog(library, &conn)) {
            Ok(assets) => return Ok(PhotosLibrary { name, assets, has_metadata: true }),
            Err(err) => eprintln!("[photos] catalog not readable, importing files only: {err}"),
        }
    }
    let assets = read_files(library);
    if assets.is_empty() {
        return Err(format!(
            "No photos found in {}. Choose a “Photos Library.photoslibrary” folder.",
            library.display()
        ));
    }
    Ok(PhotosLibrary { name, assets, has_metadata: false })
}

// ---------------------------------------------------------------------------
// Importing
// ---------------------------------------------------------------------------

/// Applies Photos metadata. New assets take everything; assets that were
/// already in the library only gain favorites, keywords and empty fields.
fn apply_metadata(conn: &mut Connection, asset_id: i64, asset: &PhotosAsset, is_new: bool) -> Result<(), String> {
    if is_new {
        if let Some(date) = &asset.created_at {
            assets::adjust_dates(conn, &[asset_id], &crate::models::DateAdjustment::Set { value: date.clone() })?;
        }
        if asset.hidden {
            assets::set_flag(conn, &[asset_id], assets::Flag::Hidden, true)?;
        }
        if asset.location.is_some() {
            crate::places::set_location(conn, asset_id, asset.location)?;
        }
    }
    if asset.favorite {
        assets::set_flag(conn, &[asset_id], assets::Flag::Favorite, true)?;
    }
    if asset.title.is_some() || asset.caption.is_some() {
        conn.execute(
            "UPDATE assets SET title = COALESCE(title, ?1), caption = COALESCE(caption, ?2) WHERE id = ?3",
            (&asset.title, &asset.caption, asset_id),
        )
        .map_err(|e| format!("Set title: {e}"))?;
        crate::fts::reindex(conn, asset_id)?;
    }
    if !asset.keywords.is_empty() {
        assets::update_keywords(conn, &[asset_id], &asset.keywords, false)?;
    }
    Ok(())
}

/// Items to import with `options`, in a stable order (by file path) so an
/// interrupted import can resume where it stopped.
pub fn import_items<'a>(library: &'a PhotosLibrary, options: &PhotosImportOptions) -> Vec<&'a PhotosAsset> {
    let mut items: Vec<&PhotosAsset> = library.importable(options).collect();
    items.sort_by(|a, b| a.path.cmp(&b.path));
    items
}

/// Records an import session (shown in Imports); returns its id.
pub fn start_session(conn: &Connection, total: u64) -> Result<i64, String> {
    conn.execute(
        "INSERT INTO imports (library_id, started_at, status, files_scanned, files_imported, duplicates_skipped)
         VALUES (1, ?1, 'running', ?2, 0, 0)",
        (Local::now().to_rfc3339(), total as i64),
    )
    .map_err(|e| format!("Record import: {e}"))?;
    Ok(conn.last_insert_rowid())
}

pub fn finish_session(conn: &Connection, import_id: i64, imported: u64, skipped: u64, status: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE imports SET completed_at = ?1, files_imported = ?2, duplicates_skipped = ?3, status = ?4 WHERE id = ?5",
        (Local::now().to_rfc3339(), imported as i64, skipped as i64, status, import_id),
    )
    .map(|_| ())
    .map_err(|e| format!("Record import: {e}"))
}

/// Imports one item (with its metadata and albums). Returns whether it was
/// new to the library. `album_ids` caches album ids across items.
pub fn import_item(
    conn: &mut Connection,
    root: &Path,
    item: &PhotosAsset,
    options: &PhotosImportOptions,
    context: ImportContext,
    album_ids: &mut HashMap<String, i64>,
) -> Result<bool, String> {
    let sha256 = media::compute_sha256(&item.path)?;
    let candidate = ImportCandidate {
        source_path: crate::storage::path_string(&item.path),
        sha256,
        media_type: item.media_type.into(),
        file_name: Some(item.file_name.clone()),
    };
    let (asset_id, is_new) = match import_one(conn, root, &candidate, context)? {
        ImportOutcome::Imported(id) => (id, true),
        ImportOutcome::Duplicate(id) => (id, false),
    };
    apply_metadata(conn, asset_id, item, is_new)?;
    if options.albums {
        for name in &item.albums {
            let album_id = match album_ids.get(name) {
                Some(id) => *id,
                None => {
                    let id = albums::find_or_create(conn, name)?;
                    album_ids.insert(name.clone(), id);
                    id
                }
            };
            albums::add_assets(conn, album_id, &[asset_id])?;
        }
    }
    Ok(is_new)
}

/// Imports a whole Photos library at once (the app uses resumable import
/// jobs, see `import_jobs`). `on_progress` receives (done, total).
#[cfg(test)]
pub fn import(
    conn: &mut Connection,
    root: &Path,
    library: &PhotosLibrary,
    options: &PhotosImportOptions,
    copy_files: bool,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<TaskReport, String> {
    let items = import_items(library, options);
    let total = items.len() as u64;
    let import_id = start_session(conn, total)?;
    let context = ImportContext { copy_files, import_id: Some(import_id) };
    let mut report = TaskReport::default();
    let mut album_ids = HashMap::new();
    for (done, item) in items.into_iter().enumerate() {
        match import_item(conn, root, item, options, context, &mut album_ids) {
            Ok(true) => report.succeeded += 1,
            Ok(false) => report.skipped += 1,
            Err(err) => report.failed.push(format!("{}: {err}", item.file_name)),
        }
        on_progress(done as u64 + 1, total);
    }
    finish_session(conn, import_id, report.succeeded, report.skipped, "success")?;
    Ok(report)
}

#[cfg(test)]
mod tests;
