//! SQLite connection handling and versioned schema migrations.
//!
//! The schema version is tracked with `PRAGMA user_version`. Each migration runs
//! once, inside an immediate transaction, so concurrent connections never apply
//! the same step twice.

use chrono::Local;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};
use std::{collections::HashSet, fs, path::Path, time::Duration};

use crate::{fts, media, storage};

pub const DB_FILE: &str = "library.sqlite";
pub const SCHEMA_VERSION: i64 = 16;
const BACKUPS_DIR: &str = "backups";

/// Opens (creating if needed) the database of a library and migrates it.
pub fn create(library_root: &Path) -> Result<Connection, String> {
    connect(library_root)
}

/// Opens the database of an existing library and migrates it.
pub fn open(library_root: &Path) -> Result<Connection, String> {
    if !library_root.join(DB_FILE).is_file() {
        return Err(format!("No library found at {}", library_root.display()));
    }
    connect(library_root)
}

fn connect(library_root: &Path) -> Result<Connection, String> {
    let conn = Connection::open(library_root.join(DB_FILE)).map_err(|e| format!("Open DB: {e}"))?;
    conn.busy_timeout(Duration::from_secs(10))
        .map_err(|e| format!("Set busy timeout: {e}"))?;
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")
        .map_err(|e| format!("Configure DB: {e}"))?;
    migrate(&conn, library_root)?;
    Ok(conn)
}

fn user_version(conn: &Connection) -> Result<i64, String> {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|e| format!("Read schema version: {e}"))
}

/// Migrations are one-way, so an existing database is snapshotted first
/// (`backups/library-v<version>-<timestamp>.sqlite`).
fn backup_before_migration(conn: &Connection, library_root: &Path, version: i64) -> Result<(), String> {
    let has_assets: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'assets')",
            [],
            |row| row.get(0),
        )
        .map_err(|e| format!("Inspect DB: {e}"))?;
    if !has_assets {
        return Ok(());
    }
    let dir = library_root.join(BACKUPS_DIR);
    fs::create_dir_all(&dir).map_err(|e| format!("Create backups dir: {e}"))?;
    let file = dir.join(format!(
        "library-v{version}-{}.sqlite",
        Local::now().format("%Y%m%d-%H%M%S")
    ));
    if file.exists() {
        return Ok(());
    }
    conn.execute("VACUUM INTO ?1", [storage::path_string(&file)])
        .map_err(|e| format!("Back up DB before migration: {e}"))?;
    Ok(())
}

fn migrate(conn: &Connection, library_root: &Path) -> Result<(), String> {
    let version = user_version(conn)?;
    if version >= SCHEMA_VERSION {
        return Ok(());
    }
    backup_before_migration(conn, library_root, version)?;
    let tx =Transaction::new_unchecked(conn, TransactionBehavior::Immediate)
        .map_err(|e| format!("Begin migration: {e}"))?;
    // Re-read inside the write lock: another connection may have migrated meanwhile.
    let mut version = user_version(&tx)?;
    while version < SCHEMA_VERSION {
        let next = version + 1;
        match next {
            1 => migrate_v1_baseline(&tx)?,
            2 => migrate_v2_indexes(&tx)?,
            3 => migrate_v3_relative_paths(&tx, library_root)?,
            4 => migrate_v4_organization(&tx)?,
            5 => migrate_v5_storage_targets(&tx)?,
            6 => migrate_v6_places(&tx)?,
            7 => migrate_v7_analysis(&tx)?,
            8 => migrate_v8_embeddings(&tx)?,
            9 => migrate_v9_people(&tx)?,
            10 => migrate_v10_events(&tx)?,
            11 => migrate_v11_event_edits_trips_birthdays(&tx)?,
            12 => migrate_v12_sharing(&tx)?,
            13 => migrate_v13_import_jobs(&tx)?,
            14 => migrate_v14_visible_timeline_index(&tx)?,
            15 => migrate_v15_duplicates(&tx)?,
            16 => migrate_v16_family(&tx)?,
            _ => return Err(format!("Unknown schema version {next}")),
        }
        tx.execute_batch(&format!("PRAGMA user_version = {next}"))
            .map_err(|e| format!("Set schema version {next}: {e}"))?;
        version = next;
    }
    tx.execute(
        "UPDATE libraries SET schema_version = ?1",
        [SCHEMA_VERSION.to_string()],
    )
    .map_err(|e| format!("Update library schema version: {e}"))?;
    tx.commit().map_err(|e| format!("Commit migration: {e}"))
}

pub(crate) fn table_columns(conn: &Connection, table: &str) -> Result<HashSet<String>, String> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| format!("Read {table} columns: {e}"))?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| format!("Read {table} columns: {e}"))?;
    rows.collect::<Result<_, _>>()
        .map_err(|e| format!("Read {table} columns: {e}"))
}

/// Baseline schema. Also upgrades pre-versioning databases that lack the
/// EXIF and soft-delete columns.
fn migrate_v1_baseline(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS libraries (
          id INTEGER PRIMARY KEY,
          path TEXT NOT NULL,
          created_at TEXT,
          schema_version TEXT
        );
        CREATE TABLE IF NOT EXISTS assets (
          id INTEGER PRIMARY KEY,
          sha256 TEXT,
          media_type TEXT,
          original_path TEXT NOT NULL,
          file_name TEXT NOT NULL,
          width INTEGER,
          height INTEGER,
          duration REAL,
          file_size INTEGER,
          captured_at TEXT,
          camera_make TEXT,
          camera_model TEXT,
          lens_model TEXT,
          f_number REAL,
          exposure_time REAL,
          iso INTEGER,
          focal_length REAL,
          deleted_at TEXT,
          imported_at TEXT
        );
        CREATE TABLE IF NOT EXISTS asset_variants (
          id INTEGER PRIMARY KEY,
          asset_id INTEGER NOT NULL,
          variant_type TEXT NOT NULL,
          path TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS imports (
          id INTEGER PRIMARY KEY,
          library_id INTEGER,
          started_at TEXT,
          completed_at TEXT,
          files_scanned INTEGER,
          files_imported INTEGER,
          duplicates_skipped INTEGER,
          status TEXT
        );
        CREATE TABLE IF NOT EXISTS albums (
          id INTEGER PRIMARY KEY,
          name TEXT NOT NULL,
          created_at TEXT
        );
        CREATE TABLE IF NOT EXISTS album_assets (
          album_id INTEGER NOT NULL,
          asset_id INTEGER NOT NULL,
          PRIMARY KEY (album_id, asset_id)
        );
        ",
    )
    .map_err(|e| format!("Create baseline schema: {e}"))?;

    let existing = table_columns(conn, "assets")?;
    let added = [
        ("camera_make", "TEXT"),
        ("camera_model", "TEXT"),
        ("lens_model", "TEXT"),
        ("f_number", "REAL"),
        ("exposure_time", "REAL"),
        ("iso", "INTEGER"),
        ("focal_length", "REAL"),
        ("deleted_at", "TEXT"),
    ];
    for (column, decl) in added {
        if !existing.contains(column) {
            conn.execute(&format!("ALTER TABLE assets ADD COLUMN {column} {decl}"), [])
                .map_err(|e| format!("Add assets.{column}: {e}"))?;
        }
    }
    Ok(())
}

/// Indexes for dedupe lookups, timeline paging and album/variant joins.
fn migrate_v2_indexes(conn: &Connection) -> Result<(), String> {
    let has_duplicate_hashes: Option<String> = conn
        .query_row(
            "SELECT sha256 FROM assets WHERE sha256 IS NOT NULL GROUP BY sha256 HAVING COUNT(*) > 1 LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("Check duplicate hashes: {e}"))?;
    let sha_index = if has_duplicate_hashes.is_some() {
        // Legacy libraries may hold duplicates; keep them readable and index anyway.
        "CREATE INDEX IF NOT EXISTS idx_assets_sha256 ON assets(sha256);"
    } else {
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_assets_sha256 ON assets(sha256);"
    };
    conn.execute_batch(sha_index)
        .map_err(|e| format!("Create sha256 index: {e}"))?;
    conn.execute_batch(
        "
        CREATE INDEX IF NOT EXISTS idx_assets_timeline
          ON assets(COALESCE(captured_at, imported_at, ''), id) WHERE deleted_at IS NULL;
        CREATE INDEX IF NOT EXISTS idx_assets_deleted
          ON assets(deleted_at, id) WHERE deleted_at IS NOT NULL;
        CREATE INDEX IF NOT EXISTS idx_asset_variants_asset
          ON asset_variants(asset_id, variant_type);
        CREATE INDEX IF NOT EXISTS idx_album_assets_asset
          ON album_assets(asset_id);
        ",
    )
    .map_err(|e| format!("Create indexes: {e}"))
}

/// Replaces absolute file paths with library-relative keys.
fn migrate_v3_relative_paths(conn: &Connection, library_root: &Path) -> Result<(), String> {
    conn.execute_batch(
        "
        ALTER TABLE assets RENAME COLUMN original_path TO original_key;
        ALTER TABLE asset_variants RENAME COLUMN path TO rel_path;
        ",
    )
    .map_err(|e| format!("Rename path columns: {e}"))?;

    for (table, column) in [("assets", "original_key"), ("asset_variants", "rel_path")] {
        let rows: Vec<(i64, String)> = {
            let mut stmt = conn
                .prepare(&format!("SELECT id, {column} FROM {table}"))
                .map_err(|e| format!("Read {table} paths: {e}"))?;
            let rows = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(|e| format!("Read {table} paths: {e}"))?;
            rows.collect::<Result<_, _>>()
                .map_err(|e| format!("Read {table} paths: {e}"))?
        };
        let mut update = conn
            .prepare(&format!("UPDATE {table} SET {column} = ?1 WHERE id = ?2"))
            .map_err(|e| format!("Prepare {table} path update: {e}"))?;
        for (id, stored) in rows {
            let key = storage::key_from_legacy_path(&stored, library_root);
            if key != stored {
                update
                    .execute((key, id))
                    .map_err(|e| format!("Update {table} path: {e}"))?;
            }
        }
    }
    Ok(())
}

/// Favorites, hidden, rotation, title/caption, keywords, file format, import
/// session link, thumbnail bookkeeping and the full-text index.
fn migrate_v4_organization(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "
        ALTER TABLE assets ADD COLUMN favorite INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE assets ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE assets ADD COLUMN rotation INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE assets ADD COLUMN title TEXT;
        ALTER TABLE assets ADD COLUMN caption TEXT;
        ALTER TABLE assets ADD COLUMN format TEXT;
        ALTER TABLE assets ADD COLUMN import_id INTEGER;
        ALTER TABLE assets ADD COLUMN thumb_version INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE assets ADD COLUMN thumb_failed_at TEXT;
        CREATE TABLE IF NOT EXISTS keywords (
          id INTEGER PRIMARY KEY,
          name TEXT NOT NULL UNIQUE COLLATE NOCASE
        );
        CREATE TABLE IF NOT EXISTS asset_keywords (
          asset_id INTEGER NOT NULL,
          keyword_id INTEGER NOT NULL,
          PRIMARY KEY (asset_id, keyword_id)
        );
        CREATE INDEX IF NOT EXISTS idx_asset_keywords_keyword ON asset_keywords(keyword_id);
        CREATE INDEX IF NOT EXISTS idx_assets_import ON assets(import_id);
        ",
    )
    .map_err(|e| format!("Add organization columns: {e}"))?;
    conn.execute_batch(fts::CREATE_TABLE)
        .map_err(|e| format!("Create search index: {e}"))?;

    let rows: Vec<(i64, String)> = {
        let mut stmt = conn
            .prepare("SELECT id, original_key FROM assets")
            .map_err(|e| format!("Read asset formats: {e}"))?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|e| format!("Read asset formats: {e}"))?;
        rows.collect::<Result<_, _>>()
            .map_err(|e| format!("Read asset formats: {e}"))?
    };
    let mut update = conn
        .prepare("UPDATE assets SET format = ?1 WHERE id = ?2")
        .map_err(|e| format!("Prepare format update: {e}"))?;
    for (id, key) in rows {
        if let Some(format) = media::extension_lowercase(Path::new(&key)) {
            update
                .execute((format, id))
                .map_err(|e| format!("Update format: {e}"))?;
        }
    }
    Ok(())
}

/// Storage locations (external drives, NAS shares), verified copies of
/// originals on them, and per-asset offload state.
fn migrate_v5_storage_targets(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS storage_targets (
          id INTEGER PRIMARY KEY,
          name TEXT NOT NULL,
          kind TEXT NOT NULL,
          location TEXT NOT NULL,
          target_uuid TEXT NOT NULL,
          enabled INTEGER NOT NULL DEFAULT 1,
          created_at TEXT,
          last_sync_at TEXT,
          last_error TEXT
        );
        CREATE TABLE IF NOT EXISTS asset_copies (
          asset_id INTEGER NOT NULL,
          target_id INTEGER NOT NULL,
          object_key TEXT NOT NULL,
          size INTEGER,
          verified_at TEXT,
          PRIMARY KEY (asset_id, target_id)
        );
        CREATE INDEX IF NOT EXISTS idx_asset_copies_target ON asset_copies(target_id);
        ALTER TABLE assets ADD COLUMN offloaded INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE assets ADD COLUMN offload_requested INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE libraries ADD COLUMN library_uuid TEXT;
        ",
    )
    .map_err(|e| format!("Create storage tables: {e}"))?;
    conn.execute(
        "UPDATE libraries SET library_uuid = ?1 WHERE library_uuid IS NULL",
        [new_uuid()],
    )
    .map_err(|e| format!("Assign library id: {e}"))?;
    Ok(())
}

/// GPS coordinates and named places; the search index gains a places column.
fn migrate_v6_places(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "
        ALTER TABLE assets ADD COLUMN latitude REAL;
        ALTER TABLE assets ADD COLUMN longitude REAL;
        ALTER TABLE assets ADD COLUMN place_id INTEGER;
        ALTER TABLE assets ADD COLUMN location_scanned INTEGER NOT NULL DEFAULT 0;
        CREATE TABLE IF NOT EXISTS places (
          id INTEGER PRIMARY KEY,
          name TEXT NOT NULL,
          country_code TEXT,
          country_names TEXT,
          latitude REAL,
          longitude REAL
        );
        CREATE INDEX IF NOT EXISTS idx_assets_place ON assets(place_id);
        DROP TABLE IF EXISTS assets_fts;
        ",
    )
    .map_err(|e| format!("Add places: {e}"))?;
    conn.execute_batch(fts::CREATE_TABLE)
        .map_err(|e| format!("Create search index: {e}"))?;
    fts::reindex_all(conn)
}

/// Which analyzer version processed each item (background analysis queue).
fn migrate_v7_analysis(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS asset_analysis (
          asset_id INTEGER NOT NULL,
          kind TEXT NOT NULL,
          version INTEGER NOT NULL,
          analyzed_at TEXT NOT NULL,
          error TEXT,
          PRIMARY KEY (asset_id, kind)
        );
        CREATE INDEX IF NOT EXISTS idx_asset_analysis_kind ON asset_analysis(kind, version);
        ",
    )
    .map_err(|e| format!("Add analysis table: {e}"))
}

/// Content search embeddings (f16 vectors, one per item and model).
fn migrate_v8_embeddings(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS asset_embeddings (
          asset_id INTEGER NOT NULL,
          model TEXT NOT NULL,
          vector BLOB NOT NULL,
          PRIMARY KEY (asset_id, model)
        );
        ",
    )
    .map_err(|e| format!("Add embeddings table: {e}"))
}

/// Faces (box, identity embedding, crop) grouped into people.
fn migrate_v9_people(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS people (
          id INTEGER PRIMARY KEY,
          name TEXT,
          key_face_id INTEGER,
          hidden INTEGER NOT NULL DEFAULT 0,
          created_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS faces (
          id INTEGER PRIMARY KEY,
          asset_id INTEGER NOT NULL,
          x REAL NOT NULL,
          y REAL NOT NULL,
          width REAL NOT NULL,
          height REAL NOT NULL,
          score REAL NOT NULL,
          embedding BLOB NOT NULL,
          crop_key TEXT,
          person_id INTEGER,
          confirmed INTEGER NOT NULL DEFAULT 0,
          created_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_faces_asset ON faces(asset_id);
        CREATE INDEX IF NOT EXISTS idx_faces_person ON faces(person_id);
        CREATE TABLE IF NOT EXISTS face_rejections (
          face_id INTEGER NOT NULL,
          person_id INTEGER NOT NULL,
          PRIMARY KEY (face_id, person_id)
        );
        ",
    )
    .map_err(|e| format!("Add people tables: {e}"))
}

/// Automatic events and a key/value table for derived-data state.
fn migrate_v10_events(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS events (
          id INTEGER PRIMARY KEY,
          title TEXT,
          kind TEXT,
          place_id INTEGER,
          start_at TEXT NOT NULL,
          end_at TEXT NOT NULL,
          cover_asset_id INTEGER,
          asset_count INTEGER NOT NULL,
          created_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS event_assets (
          event_id INTEGER NOT NULL,
          asset_id INTEGER NOT NULL,
          PRIMARY KEY (event_id, asset_id)
        );
        CREATE INDEX IF NOT EXISTS idx_event_assets_asset ON event_assets(asset_id);
        CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT);
        ",
    )
    .map_err(|e| format!("Add events tables: {e}"))
}

/// Edited (manual) events, photos removed from events, trips and birthdays.
fn migrate_v11_event_edits_trips_birthdays(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "
        ALTER TABLE events ADD COLUMN manual INTEGER NOT NULL DEFAULT 0;
        CREATE TABLE IF NOT EXISTS event_exclusions (asset_id INTEGER PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS trips (
          id INTEGER PRIMARY KEY,
          title TEXT,
          place_id INTEGER,
          country_code TEXT,
          start_at TEXT NOT NULL,
          end_at TEXT NOT NULL,
          created_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS trip_events (
          trip_id INTEGER NOT NULL,
          event_id INTEGER NOT NULL,
          PRIMARY KEY (trip_id, event_id)
        );
        ALTER TABLE people ADD COLUMN birthday TEXT;
        ",
    )
    .map_err(|e| format!("Add event edits, trips and birthdays: {e}"))
}

/// Groups of people and sharing suggestions.
fn migrate_v12_sharing(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS person_groups (
          id INTEGER PRIMARY KEY,
          name TEXT NOT NULL,
          automation TEXT NOT NULL DEFAULT 'suggest',
          created_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS person_group_members (
          group_id INTEGER NOT NULL,
          person_id INTEGER NOT NULL,
          PRIMARY KEY (group_id, person_id)
        );
        CREATE TABLE IF NOT EXISTS share_suggestions (
          event_id INTEGER NOT NULL,
          group_id INTEGER NOT NULL,
          status TEXT NOT NULL,
          prepared_path TEXT,
          created_at TEXT NOT NULL,
          PRIMARY KEY (event_id, group_id)
        );
        ",
    )
    .map_err(|e| format!("Add sharing tables: {e}"))
}

/// Resumable background imports (Apple Photos libraries).
fn migrate_v13_import_jobs(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS import_jobs (
          id INTEGER PRIMARY KEY,
          kind TEXT NOT NULL,
          source TEXT NOT NULL,
          name TEXT NOT NULL,
          options TEXT NOT NULL,
          status TEXT NOT NULL,
          phase TEXT,
          total INTEGER NOT NULL DEFAULT 0,
          done INTEGER NOT NULL DEFAULT 0,
          imported INTEGER NOT NULL DEFAULT 0,
          skipped INTEGER NOT NULL DEFAULT 0,
          failed INTEGER NOT NULL DEFAULT 0,
          errors TEXT,
          error TEXT,
          import_id INTEGER,
          created_at TEXT NOT NULL,
          updated_at TEXT,
          finished_at TEXT
        );
        ",
    )
    .map_err(|e| format!("Add import jobs: {e}"))
}

/// Fingerprints of items, pairs of duplicates and the pairs that are not.
fn migrate_v15_duplicates(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS asset_fingerprints (
          asset_id INTEGER PRIMARY KEY,
          pixels BLOB NOT NULL,
          keys BLOB NOT NULL
        );
        CREATE TABLE IF NOT EXISTS duplicate_pairs (
          a INTEGER NOT NULL,
          b INTEGER NOT NULL,
          similarity REAL NOT NULL,
          PRIMARY KEY (a, b)
        );
        CREATE TABLE IF NOT EXISTS duplicate_dismissals (
          a INTEGER NOT NULL,
          b INTEGER NOT NULL,
          PRIMARY KEY (a, b)
        );
        ",
    )
    .map_err(|e| format!("Add duplicates tables: {e}"))
}

/// Index of the visible items in timeline order: counting them and finding a
/// page of the grid read only the index (no table rows), which keeps deep
/// scrolling fast in large libraries.
fn migrate_v14_visible_timeline_index(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_assets_visible_timeline
           ON assets(COALESCE(captured_at, imported_at, ''), id) WHERE deleted_at IS NULL AND hidden = 0;",
    )
    .map_err(|e| format!("Add visible timeline index: {e}"))
}

/// Family library: who shared each item, stable album ids, the last synced
/// value of each shared field, members, and the names of faces received
/// from the family.
fn migrate_v16_family(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "
        ALTER TABLE assets ADD COLUMN owner TEXT;
        CREATE INDEX IF NOT EXISTS idx_assets_owner ON assets(owner);
        ALTER TABLE albums ADD COLUMN uuid TEXT;
        CREATE TABLE IF NOT EXISTS family_state (
          item TEXT NOT NULL,
          field TEXT NOT NULL,
          value TEXT,
          stamp TEXT NOT NULL,
          PRIMARY KEY (item, field)
        );
        CREATE TABLE IF NOT EXISTS family_members (
          id INTEGER PRIMARY KEY,
          member TEXT NOT NULL UNIQUE,
          name TEXT NOT NULL,
          seq INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS family_face_names (
          id INTEGER PRIMARY KEY,
          item TEXT NOT NULL,
          x REAL NOT NULL,
          y REAL NOT NULL,
          width REAL NOT NULL,
          height REAL NOT NULL,
          name TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_family_face_names_item ON family_face_names(item);
        ",
    )
    .map_err(|e| format!("Add family tables: {e}"))
}

/// Random-enough identifier (hex) without an extra dependency.
pub fn new_uuid() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let seed = format!("{nanos}-{}-{:p}", std::process::id(), &nanos);
    media::sha256_bytes(seed.as_bytes())[..32].to_string()
}

pub fn library_uuid(conn: &Connection) -> Result<String, String> {
    let existing: Option<String> = conn
        .query_row("SELECT library_uuid FROM libraries LIMIT 1", [], |row| row.get(0))
        .optional()
        .map_err(|e| format!("Read library id: {e}"))?
        .flatten();
    match existing {
        Some(uuid) => Ok(uuid),
        None => {
            let uuid = new_uuid();
            conn.execute("UPDATE libraries SET library_uuid = ?1", [&uuid])
                .map_err(|e| format!("Assign library id: {e}"))?;
            Ok(uuid)
        }
    }
}

/// Records the library row on first open.
pub fn ensure_library_row(conn: &Connection, library_root: &Path) -> Result<(), String> {
    let exists: Option<i64> = conn
        .query_row("SELECT id FROM libraries LIMIT 1", [], |row| row.get(0))
        .optional()
        .map_err(|e| format!("Query libraries: {e}"))?;
    if exists.is_none() {
        conn.execute(
            "INSERT INTO libraries (path, created_at, schema_version, library_uuid) VALUES (?1, ?2, ?3, ?4)",
            (
                storage::path_string(library_root),
                Local::now().to_rfc3339(),
                SCHEMA_VERSION.to_string(),
                new_uuid(),
            ),
        )
        .map_err(|e| format!("Insert library: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn migrates_legacy_absolute_paths() -> Result<(), String> {
        let temp = tempdir().map_err(|e| e.to_string())?;
        let root = temp.path();
        let original = root.join("originals").join("ab").join("cd").join("abcd.jpg");
        let thumb = root.join("thumbs-medium").join("ab").join("cd").join("abcd.jpg");
        {
            // Pre-versioning library: absolute paths, no EXIF columns.
            let legacy = Connection::open(root.join(DB_FILE)).map_err(|e| e.to_string())?;
            legacy
                .execute_batch(
                    "CREATE TABLE assets (id INTEGER PRIMARY KEY, sha256 TEXT, media_type TEXT,
                       original_path TEXT NOT NULL, file_name TEXT NOT NULL, width INTEGER, height INTEGER,
                       duration REAL, file_size INTEGER, captured_at TEXT, imported_at TEXT);
                     CREATE TABLE asset_variants (id INTEGER PRIMARY KEY, asset_id INTEGER NOT NULL,
                       variant_type TEXT NOT NULL, path TEXT NOT NULL);",
                )
                .map_err(|e| e.to_string())?;
            legacy
                .execute(
                    "INSERT INTO assets (id, sha256, media_type, original_path, file_name) VALUES (1, 'abcd', 'image', ?1, 'a.jpg')",
                    [storage::path_string(&original)],
                )
                .map_err(|e| e.to_string())?;
            legacy
                .execute(
                    "INSERT INTO asset_variants (asset_id, variant_type, path) VALUES (1, 'medium_thumb', ?1)",
                    [storage::path_string(&thumb)],
                )
                .map_err(|e| e.to_string())?;
        }

        let conn = open(root)?;
        assert_eq!(user_version(&conn)?, SCHEMA_VERSION);
        let key: String = conn
            .query_row("SELECT original_key FROM assets WHERE id = 1", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        assert_eq!(key, "originals/ab/cd/abcd.jpg");
        let thumb_key: String = conn
            .query_row("SELECT rel_path FROM asset_variants WHERE asset_id = 1", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        assert_eq!(thumb_key, "thumbs-medium/ab/cd/abcd.jpg");
        assert!(table_columns(&conn, "assets")?.contains("deleted_at"));

        // The pre-migration database was snapshotted and still has the old schema.
        let backups: Vec<_> = fs::read_dir(root.join(BACKUPS_DIR))
            .map_err(|e| e.to_string())?
            .collect();
        assert_eq!(backups.len(), 1);
        let backup_path = backups[0].as_ref().map_err(|e| e.to_string())?.path();
        let backup = Connection::open(backup_path).map_err(|e| e.to_string())?;
        assert!(table_columns(&backup, "assets")?.contains("original_path"));
        Ok(())
    }

    #[test]
    fn open_requires_existing_library() {
        let temp = tempdir().unwrap();
        assert!(open(temp.path()).is_err());
        assert!(create(temp.path()).is_ok());
        assert!(open(temp.path()).is_ok());
    }
}
