//! Asset queries and mutations: scoped paging, navigation, timeline grouping,
//! metadata edits, insertion and deletion.

use chrono::{DateTime, Duration, Local};
use rusqlite::{types::Value, Connection, OptionalExtension, Row, ToSql};
use std::{fs, path::Path};

use crate::{
    faces, fts, media,
    models::{
        AssetCopy, AssetNeighbors, AssetQuery, AssetScope, AssetSummary, AssetTile, DateAdjustment, LocatedAsset,
        TimelineSample,
        Granularity, MediaFilter, TimelineGroup,
    },
    storage,
};

/// Must match the expression of `idx_assets_timeline`.
const TIMELINE_KEY: &str = "COALESCE(a.captured_at, a.imported_at, '')";
const VISIBLE: &str = "a.deleted_at IS NULL AND a.hidden = 0";

type Params<'a> = Vec<(&'a str, &'a dyn ToSql)>;

/// SQL fragments describing the rows and order of a query.
struct QuerySql {
    from: &'static str,
    filter: String,
    sort_key: &'static str,
    descending: bool,
    params: Vec<(&'static str, Value)>,
}

impl QuerySql {
    fn new(query: &AssetQuery) -> Self {
        let mut params = Vec::new();
        let timeline = |from: &'static str, filter: String| (from, filter, TIMELINE_KEY, query.newest_first);
        let (from, mut filter, sort_key, descending) = match query.scope {
            AssetScope::Library => timeline("assets a", VISIBLE.into()),
            AssetScope::Album { album_id } => {
                params.push((":album_id", Value::Integer(album_id)));
                timeline(
                    "album_assets aa JOIN assets a ON a.id = aa.asset_id",
                    format!("aa.album_id = :album_id AND {VISIBLE}"),
                )
            }
            AssetScope::Favorites => timeline("assets a", format!("{VISIBLE} AND a.favorite = 1")),
            AssetScope::Videos => timeline("assets a", format!("{VISIBLE} AND a.media_type = 'video'")),
            AssetScope::Raw => timeline(
                "assets a",
                format!(
                    "{VISIBLE} AND a.format IN ({})",
                    media::RAW_EXTENSIONS
                        .iter()
                        .map(|ext| format!("'{ext}'"))
                        .collect::<Vec<_>>()
                        .join(",")
                ),
            ),
            AssetScope::Hidden => timeline("assets a", "a.deleted_at IS NULL AND a.hidden = 1".into()),
            AssetScope::Import { import_id } => {
                params.push((":import_id", Value::Integer(import_id)));
                timeline("assets a", format!("{VISIBLE} AND a.import_id = :import_id"))
            }
            AssetScope::Person { person_id } => {
                params.push((":person_id", Value::Integer(person_id)));
                timeline(
                    "assets a",
                    format!("{VISIBLE} AND a.id IN (SELECT asset_id FROM faces WHERE person_id = :person_id)"),
                )
            }
            AssetScope::Event { event_id } => {
                params.push((":event_id", Value::Integer(event_id)));
                timeline(
                    "assets a",
                    format!("{VISIBLE} AND a.id IN (SELECT asset_id FROM event_assets WHERE event_id = :event_id)"),
                )
            }
            AssetScope::Trip { trip_id } => {
                params.push((":trip_id", Value::Integer(trip_id)));
                timeline(
                    "assets a",
                    format!(
                        "{VISIBLE} AND a.id IN (SELECT ea.asset_id FROM trip_events te
                           JOIN event_assets ea ON ea.event_id = te.event_id WHERE te.trip_id = :trip_id)"
                    ),
                )
            }
            AssetScope::Member { member_id } => {
                params.push((":member_id", Value::Integer(member_id)));
                // Items not shared yet belong to this computer's member.
                timeline(
                    "assets a",
                    format!(
                        "{VISIBLE} AND COALESCE(a.owner, (SELECT value FROM meta WHERE key = 'family_member'))
                           = (SELECT member FROM family_members WHERE id = :member_id)"
                    ),
                )
            }
            AssetScope::Deleted => ("assets a", "a.deleted_at IS NOT NULL".into(), "a.deleted_at", true),
        };
        match query.filter {
            MediaFilter::All => {}
            MediaFilter::Favorites => filter.push_str(" AND a.favorite = 1"),
            MediaFilter::Photos => filter.push_str(" AND COALESCE(a.media_type, 'image') = 'image'"),
            MediaFilter::Videos => filter.push_str(" AND a.media_type = 'video'"),
            MediaFilter::Offloaded => filter.push_str(" AND a.offloaded = 1"),
            MediaFilter::NotBackedUp => filter.push_str(&format!(" AND NOT {BACKED_UP}")),
        }
        if let Some(ids) = &query.only_ids {
            filter.push_str(" AND a.id IN (SELECT value FROM json_each(:only_ids))");
            params.push((":only_ids", Value::Text(serde_json::to_string(ids).unwrap_or_else(|_| "[]".into()))));
        }
        let text_match = query.search.as_deref().and_then(fts::match_expression);
        let content_match = query.content_matches.as_ref().map(|ids| {
            serde_json::to_string(ids).unwrap_or_else(|_| "[]".into())
        });
        // People are found by name (names are not in the text index, which
        // may leave this computer in database snapshots).
        let person_match = query
            .search
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(|text| format!("{}%", text.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")));
        let mut clauses = Vec::new();
        if let Some(expression) = text_match {
            clauses.push("a.id IN (SELECT rowid FROM assets_fts WHERE assets_fts MATCH :search)");
            params.push((":search", Value::Text(expression)));
        }
        if let Some(ids) = content_match {
            clauses.push("a.id IN (SELECT value FROM json_each(:content))");
            params.push((":content", Value::Text(ids)));
        }
        if let Some(pattern) = person_match {
            clauses.push(
                "a.id IN (SELECT f.asset_id FROM faces f JOIN people p ON p.id = f.person_id
                          WHERE p.hidden = 0
                            AND (p.name LIKE :person ESCAPE '\\' OR p.name LIKE '% ' || :person ESCAPE '\\'))",
            );
            // Names starting with the text, or with a word starting with it.
            params.push((":person", Value::Text(pattern)));
        }
        if !clauses.is_empty() {
            filter.push_str(&format!(" AND ({})", clauses.join(" OR ")));
        }
        Self { from, filter, sort_key, descending, params }
    }

    fn order_by(&self, reversed: bool) -> String {
        let dir = if self.descending != reversed { "DESC" } else { "ASC" };
        format!("ORDER BY {key} {dir}, a.id {dir}", key = self.sort_key)
    }

    /// Row-value comparison selecting rows displayed before (or after) `(:key, :id)`.
    fn position_filter(&self, before: bool) -> String {
        let op = if before != self.descending { "<" } else { ">" };
        format!("({key}, a.id) {op} (:key, :id)", key = self.sort_key)
    }

    fn bind<'a>(&'a self, extra: &[(&'a str, &'a dyn ToSql)]) -> Params<'a> {
        self.params
            .iter()
            .map(|(name, value)| (*name, value as &dyn ToSql))
            .chain(extra.iter().copied())
            .collect()
    }
}

fn resolve_string(root: &Path, key: &str) -> String {
    storage::path_string(&storage::resolve(root, key))
}

fn tile_from_row(row: &Row<'_>, root: &Path) -> rusqlite::Result<AssetTile> {
    let thumb_key: Option<String> = row.get(3)?;
    Ok(AssetTile {
        id: row.get(0)?,
        file_name: row.get(1)?,
        media_type: row.get::<_, Option<String>>(2)?.unwrap_or_else(|| "image".into()),
        thumb_path: thumb_key.map(|key| resolve_string(root, &key)),
        thumb_version: row.get(4)?,
        favorite: row.get(5)?,
        duration: row.get(6)?,
        offloaded: row.get(7)?,
        backed_up: row.get(8)?,
    })
}

/// True when the asset has a verified copy on a storage target.
const BACKED_UP: &str =
    "EXISTS (SELECT 1 FROM asset_copies c WHERE c.asset_id = a.id AND c.verified_at IS NOT NULL)";

const TILE_COLUMNS: &str = "a.id, a.file_name, a.media_type, v.rel_path, a.thumb_version, a.favorite, a.duration,
    a.offloaded, EXISTS (SELECT 1 FROM asset_copies c WHERE c.asset_id = a.id AND c.verified_at IS NOT NULL)";
const THUMB_JOIN: &str =
    "LEFT JOIN asset_variants v ON v.asset_id = a.id AND v.variant_type = 'medium_thumb'";

pub fn count(conn: &Connection, query: &AssetQuery) -> Result<i64, String> {
    let sql = QuerySql::new(query);
    conn.query_row(
        &format!("SELECT COUNT(*) FROM {} WHERE {}", sql.from, sql.filter),
        sql.bind(&[]).as_slice(),
        |row| row.get(0),
    )
    .map_err(|e| format!("Count assets: {e}"))
}

pub fn list_tiles(
    conn: &Connection,
    root: &Path,
    query: &AssetQuery,
    offset: i64,
    limit: i64,
) -> Result<Vec<AssetTile>, String> {
    let sql = QuerySql::new(query);
    // Two steps: the page's ids (read from an index, cheap to skip over),
    // then the tile details for those ids only. A single query would build
    // every skipped row (joins included) before reaching a deep offset.
    let dir = if sql.descending { "DESC" } else { "ASC" };
    let mut stmt = conn
        .prepare_cached(&format!(
            "WITH page AS (
               SELECT a.id AS page_id, {key} AS page_key FROM {from} WHERE {filter} {order} LIMIT :limit OFFSET :offset
             )
             SELECT {TILE_COLUMNS} FROM page JOIN assets a ON a.id = page.page_id {THUMB_JOIN}
             ORDER BY page.page_key {dir}, page.page_id {dir}",
            key = sql.sort_key,
            from = sql.from,
            filter = sql.filter,
            order = sql.order_by(false),
        ))
        .map_err(|e| format!("Prepare list assets: {e}"))?;
    let rows = stmt
        .query_map(
            sql.bind(&[(":limit", &limit), (":offset", &offset)]).as_slice(),
            |row| tile_from_row(row, root),
        )
        .map_err(|e| format!("List assets: {e}"))?;
    rows.collect::<Result<_, _>>()
        .map_err(|e| format!("Read asset row: {e}"))
}

/// Items of a query that have GPS coordinates (for the map), in view order.
pub fn located(conn: &Connection, root: &Path, query: &AssetQuery) -> Result<Vec<LocatedAsset>, String> {
    let sql = QuerySql::new(query);
    let mut stmt = conn
        .prepare(&format!(
            "SELECT a.id, a.latitude, a.longitude, v.rel_path, a.thumb_version, COALESCE(a.media_type, 'image'), a.captured_at,
                    pl.name, pl.country_code
             FROM {} {THUMB_JOIN} LEFT JOIN places pl ON pl.id = a.place_id
             WHERE {} AND a.latitude IS NOT NULL AND a.longitude IS NOT NULL {}",
            sql.from,
            sql.filter,
            sql.order_by(false)
        ))
        .map_err(|e| format!("Prepare located assets: {e}"))?;
    let rows = stmt
        .query_map(sql.bind(&[]).as_slice(), |row| {
            let thumb: Option<String> = row.get(3)?;
            Ok(LocatedAsset {
                id: row.get(0)?,
                latitude: row.get(1)?,
                longitude: row.get(2)?,
                thumb_path: thumb.map(|key| resolve_string(root, &key)),
                thumb_version: row.get(4)?,
                media_type: row.get(5)?,
                captured_at: row.get(6)?,
                place_name: row.get(7)?,
                country_code: row.get(8)?,
            })
        })
        .map_err(|e| format!("List located assets: {e}"))?;
    rows.collect::<Result<_, _>>().map_err(|e| format!("Read located asset: {e}"))
}

pub fn list_ids(conn: &Connection, query: &AssetQuery, offset: i64, limit: i64) -> Result<Vec<i64>, String> {
    let sql = QuerySql::new(query);
    let mut stmt = conn
        .prepare_cached(&format!(
            "SELECT a.id FROM {} WHERE {} {} LIMIT :limit OFFSET :offset",
            sql.from,
            sql.filter,
            sql.order_by(false)
        ))
        .map_err(|e| format!("Prepare list ids: {e}"))?;
    let rows = stmt
        .query_map(
            sql.bind(&[(":limit", &limit), (":offset", &offset)]).as_slice(),
            |row| row.get(0),
        )
        .map_err(|e| format!("List ids: {e}"))?;
    rows.collect::<Result<_, _>>()
        .map_err(|e| format!("Read id row: {e}"))
}

pub fn neighbors(conn: &Connection, query: &AssetQuery, asset_id: i64) -> Result<AssetNeighbors, String> {
    let sql = QuerySql::new(query);
    let key: Option<String> = conn
        .query_row(
            &format!(
                "SELECT {} FROM {} WHERE {} AND a.id = :id",
                sql.sort_key, sql.from, sql.filter
            ),
            sql.bind(&[(":id", &asset_id)]).as_slice(),
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("Locate asset: {e}"))?;
    let Some(key) = key else {
        return Ok(AssetNeighbors { index: None, previous: None, next: None });
    };
    let position: [(&str, &dyn ToSql); 2] = [(":key", &key), (":id", &asset_id)];

    let adjacent = |before: bool| -> Result<Option<i64>, String> {
        conn.query_row(
            &format!(
                "SELECT a.id FROM {} WHERE {} AND {} {} LIMIT 1",
                sql.from,
                sql.filter,
                sql.position_filter(before),
                sql.order_by(before)
            ),
            sql.bind(&position).as_slice(),
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("Find adjacent asset: {e}"))
    };
    let index: i64 = conn
        .query_row(
            &format!(
                "SELECT COUNT(*) FROM {} WHERE {} AND {}",
                sql.from,
                sql.filter,
                sql.position_filter(true)
            ),
            sql.bind(&position).as_slice(),
            |row| row.get(0),
        )
        .map_err(|e| format!("Count preceding assets: {e}"))?;

    Ok(AssetNeighbors {
        index: Some(index),
        previous: adjacent(true)?,
        next: adjacent(false)?,
    })
}

/// Groups the assets of a query by year, month or day, in display order.
/// Covers (first thumbnail of each group) are only looked up when requested.
/// Up to `limit` thumbnails of one timeline group, evenly spread from its
/// first to its last item in time (for the hover preview of its card).
pub fn timeline_samples(
    conn: &Connection,
    root: &Path,
    query: &AssetQuery,
    granularity: Granularity,
    key: &str,
    limit: usize,
) -> Result<Vec<TimelineSample>, String> {
    let sql = QuerySql::new(query);
    let prefix_len = match granularity {
        Granularity::Year => 4,
        Granularity::Month => 7,
        Granularity::Day => 10,
    };
    // Oldest first whatever the view's sort order: left is the start.
    let reversed = sql.descending;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT v.rel_path, a.thumb_version FROM {} {THUMB_JOIN}
             WHERE {} AND substr({}, 1, {prefix_len}) = :group AND v.rel_path IS NOT NULL {}",
            sql.from,
            sql.filter,
            sql.sort_key,
            sql.order_by(reversed)
        ))
        .map_err(|e| format!("Prepare timeline samples: {e}"))?;
    let all: Vec<(String, i64)> = stmt
        .query_map(sql.bind(&[(":group", &key)]).as_slice(), |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|e| format!("Query timeline samples: {e}"))?
        .collect::<Result<_, _>>()
        .map_err(|e| format!("Read timeline sample: {e}"))?;
    let picked: Vec<usize> = if all.len() <= limit {
        (0..all.len()).collect()
    } else if limit <= 1 {
        vec![0]
    } else {
        // First and last always included, the others evenly in between.
        (0..limit).map(|i| i * (all.len() - 1) / (limit - 1)).collect()
    };
    Ok(picked
        .into_iter()
        .map(|i| TimelineSample { thumb_path: resolve_string(root, &all[i].0), thumb_version: all[i].1 })
        .collect())
}

pub fn timeline_groups(
    conn: &Connection,
    root: &Path,
    query: &AssetQuery,
    granularity: Granularity,
    with_covers: bool,
) -> Result<Vec<TimelineGroup>, String> {
    let sql = QuerySql::new(query);
    let prefix_len = match granularity {
        Granularity::Year => 4,
        Granularity::Month => 7,
        Granularity::Day => 10,
    };
    let group_expr = format!("substr({}, 1, {prefix_len})", sql.sort_key);
    let dir = if sql.descending { "DESC" } else { "ASC" };
    let counts: Vec<(String, i64)> = {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {group_expr} AS g, COUNT(*) FROM {} WHERE {} GROUP BY g ORDER BY g {dir}",
                sql.from, sql.filter
            ))
            .map_err(|e| format!("Prepare timeline: {e}"))?;
        let rows = stmt
            .query_map(sql.bind(&[]).as_slice(), |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|e| format!("Query timeline: {e}"))?;
        rows.collect::<Result<_, _>>()
            .map_err(|e| format!("Read timeline row: {e}"))?
    };

    let mut cover_stmt = if with_covers {
        Some(
            conn.prepare(&format!(
                "SELECT v.rel_path, a.thumb_version FROM {} {THUMB_JOIN}
                 WHERE {} AND {group_expr} = :group AND v.rel_path IS NOT NULL {} LIMIT 1",
                sql.from,
                sql.filter,
                sql.order_by(false)
            ))
            .map_err(|e| format!("Prepare timeline covers: {e}"))?,
        )
    } else {
        None
    };

    let mut groups = Vec::with_capacity(counts.len());
    let mut start_index = 0;
    for (key, count) in counts {
        let cover = match cover_stmt.as_mut() {
            Some(stmt) => stmt
                .query_row(sql.bind(&[(":group", &key)]).as_slice(), |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                })
                .optional()
                .map_err(|e| format!("Read timeline cover: {e}"))?,
            None => None,
        };
        groups.push(TimelineGroup {
            key,
            count,
            start_index,
            cover_version: cover.as_ref().map_or(0, |(_, version)| *version),
            cover_path: cover.map(|(key, _)| resolve_string(root, &key)),
        });
        start_index += count;
    }
    Ok(groups)
}

pub fn get(conn: &Connection, root: &Path, asset_id: i64) -> Result<Option<AssetSummary>, String> {
    let summary = conn
        .query_row(
            "SELECT a.id, a.media_type, a.format, a.original_key, p.rel_path, a.file_name, a.file_size,
                    a.imported_at, v.rel_path, a.thumb_version, a.width, a.height, a.duration,
                    a.captured_at, a.camera_make, a.camera_model, a.lens_model, a.f_number,
                    a.exposure_time, a.iso, a.focal_length, a.deleted_at, a.favorite, a.hidden,
                    a.rotation, a.title, a.caption, a.offloaded, a.offload_requested,
                    a.latitude, a.longitude, pl.name, pl.country_code,
                    (SELECT m.name FROM family_members m WHERE m.member = a.owner)
             FROM assets a
             LEFT JOIN places pl ON pl.id = a.place_id
             LEFT JOIN asset_variants v ON v.asset_id = a.id AND v.variant_type = 'medium_thumb'
             LEFT JOIN asset_variants p ON p.asset_id = a.id AND p.variant_type = 'preview'
             WHERE a.id = ?1",
            [asset_id],
            |row| {
                let original_key: String = row.get(3)?;
                let preview_key: Option<String> = row.get(4)?;
                let thumb_key: Option<String> = row.get(8)?;
                let original_path = resolve_string(root, &original_key);
                Ok(AssetSummary {
                    id: row.get(0)?,
                    media_type: row.get::<_, Option<String>>(1)?.unwrap_or_else(|| "image".into()),
                    format: row.get(2)?,
                    is_referenced: Path::new(&original_key).is_absolute(),
                    display_path: preview_key
                        .map(|key| resolve_string(root, &key))
                        .unwrap_or_else(|| original_path.clone()),
                    original_path,
                    file_name: row.get(5)?,
                    file_size: row.get(6)?,
                    imported_at: row.get(7)?,
                    thumb_path: thumb_key.map(|key| resolve_string(root, &key)),
                    thumb_version: row.get(9)?,
                    width: row.get(10)?,
                    height: row.get(11)?,
                    duration: row.get(12)?,
                    captured_at: row.get(13)?,
                    camera_make: row.get(14)?,
                    camera_model: row.get(15)?,
                    lens_model: row.get(16)?,
                    f_number: row.get(17)?,
                    exposure_time: row.get(18)?,
                    iso: row.get(19)?,
                    focal_length: row.get(20)?,
                    deleted_at: row.get(21)?,
                    favorite: row.get(22)?,
                    hidden: row.get(23)?,
                    rotation: row.get(24)?,
                    title: row.get(25)?,
                    caption: row.get(26)?,
                    offloaded: row.get(27)?,
                    offload_requested: row.get(28)?,
                    latitude: row.get(29)?,
                    longitude: row.get(30)?,
                    place_name: row.get(31)?,
                    country_code: row.get(32)?,
                    added_by: row.get(33)?,
                    display_ready: true,
                    keywords: Vec::new(),
                    copies: Vec::new(),
                })
            },
        )
        .optional()
        .map_err(|e| format!("Get asset: {e}"))?;
    let Some(mut summary) = summary else {
        return Ok(None);
    };
    summary.keywords = asset_keywords(conn, asset_id)?;
    summary.copies = asset_copies(conn, asset_id)?;
    summary.display_ready = Path::new(&summary.display_path).is_file();
    Ok(Some(summary))
}

fn asset_copies(conn: &Connection, asset_id: i64) -> Result<Vec<AssetCopy>, String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT t.name, c.verified_at FROM asset_copies c JOIN storage_targets t ON t.id = c.target_id
             WHERE c.asset_id = ?1 ORDER BY t.id",
        )
        .map_err(|e| format!("Prepare copies: {e}"))?;
    let rows = stmt
        .query_map([asset_id], |row| Ok(AssetCopy { target_name: row.get(0)?, verified_at: row.get(1)? }))
        .map_err(|e| format!("Query copies: {e}"))?;
    rows.collect::<Result<_, _>>()
        .map_err(|e| format!("Read copy: {e}"))
}

pub fn find_by_sha(conn: &Connection, sha256: &str) -> Result<Option<i64>, String> {
    conn.prepare_cached("SELECT id FROM assets WHERE sha256 = ?1 LIMIT 1")
        .and_then(|mut stmt| stmt.query_row([sha256], |row| row.get(0)).optional())
        .map_err(|e| format!("Check duplicate: {e}"))
}

// ---------------------------------------------------------------------------
// Metadata edits
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
pub enum Flag {
    Favorite,
    Hidden,
}

pub fn set_flag(conn: &mut Connection, asset_ids: &[i64], flag: Flag, value: bool) -> Result<(), String> {
    let column = match flag {
        Flag::Favorite => "favorite",
        Flag::Hidden => "hidden",
    };
    let tx = conn.transaction().map_err(|e| format!("Begin update: {e}"))?;
    {
        let mut stmt = tx
            .prepare(&format!("UPDATE assets SET {column} = ?1 WHERE id = ?2"))
            .map_err(|e| format!("Prepare {column} update: {e}"))?;
        for asset_id in asset_ids {
            stmt.execute((value, asset_id))
                .map_err(|e| format!("Update {column}: {e}"))?;
        }
    }
    tx.commit().map_err(|e| format!("Commit update: {e}"))
}

fn normalized(text: Option<String>) -> Option<String> {
    text.map(|value| value.trim().to_string()).filter(|value| !value.is_empty())
}

pub fn update_info(
    conn: &Connection,
    asset_id: i64,
    title: Option<String>,
    caption: Option<String>,
) -> Result<(), String> {
    conn.execute(
        "UPDATE assets SET title = ?1, caption = ?2 WHERE id = ?3",
        (normalized(title), normalized(caption), asset_id),
    )
    .map_err(|e| format!("Update info: {e}"))?;
    fts::reindex(conn, asset_id)
}

fn asset_keywords(conn: &Connection, asset_id: i64) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT k.name FROM asset_keywords ak JOIN keywords k ON k.id = ak.keyword_id
             WHERE ak.asset_id = ?1 ORDER BY k.name COLLATE NOCASE",
        )
        .map_err(|e| format!("Prepare keywords: {e}"))?;
    let rows = stmt
        .query_map([asset_id], |row| row.get(0))
        .map_err(|e| format!("Query keywords: {e}"))?;
    rows.collect::<Result<_, _>>()
        .map_err(|e| format!("Read keyword: {e}"))
}

/// Keywords used by at least one asset, alphabetically.
pub fn list_keywords(conn: &Connection) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT k.name FROM keywords k
             WHERE EXISTS (SELECT 1 FROM asset_keywords ak WHERE ak.keyword_id = k.id)
             ORDER BY k.name COLLATE NOCASE",
        )
        .map_err(|e| format!("Prepare keywords: {e}"))?;
    let rows = stmt
        .query_map([], |row| row.get(0))
        .map_err(|e| format!("Query keywords: {e}"))?;
    rows.collect::<Result<_, _>>()
        .map_err(|e| format!("Read keyword: {e}"))
}

fn keyword_id(conn: &Connection, name: &str) -> Result<i64, String> {
    conn.execute("INSERT OR IGNORE INTO keywords (name) VALUES (?1)", [name])
        .map_err(|e| format!("Insert keyword: {e}"))?;
    conn.query_row("SELECT id FROM keywords WHERE name = ?1", [name], |row| row.get(0))
        .map_err(|e| format!("Read keyword id: {e}"))
}

/// Replaces the keywords of an asset inside the caller's transaction.
pub(crate) fn set_keywords(conn: &Connection, asset_id: i64, keywords: &[String]) -> Result<(), String> {
    conn.execute("DELETE FROM asset_keywords WHERE asset_id = ?1", [asset_id])
        .map_err(|e| format!("Clear keywords: {e}"))?;
    for name in keywords.iter().filter_map(|name| normalized(Some(name.clone()))) {
        conn.execute(
            "INSERT OR IGNORE INTO asset_keywords (asset_id, keyword_id) VALUES (?1, ?2)",
            (asset_id, keyword_id(conn, &name)?),
        )
        .map_err(|e| format!("Add keyword: {e}"))?;
    }
    fts::reindex(conn, asset_id)
}

/// Replaces the keywords of one asset (`replace = true`) or adds keywords to
/// several assets.
pub fn update_keywords(
    conn: &mut Connection,
    asset_ids: &[i64],
    keywords: &[String],
    replace: bool,
) -> Result<(), String> {
    let names: Vec<String> = keywords
        .iter()
        .filter_map(|name| normalized(Some(name.clone())))
        .collect();
    let tx = conn.transaction().map_err(|e| format!("Begin keywords: {e}"))?;
    let ids = names
        .iter()
        .map(|name| keyword_id(&tx, name))
        .collect::<Result<Vec<_>, _>>()?;
    for asset_id in asset_ids {
        if replace {
            tx.execute("DELETE FROM asset_keywords WHERE asset_id = ?1", [asset_id])
                .map_err(|e| format!("Clear keywords: {e}"))?;
        }
        for keyword in &ids {
            tx.execute(
                "INSERT OR IGNORE INTO asset_keywords (asset_id, keyword_id) VALUES (?1, ?2)",
                (asset_id, keyword),
            )
            .map_err(|e| format!("Add keyword: {e}"))?;
        }
        fts::reindex(&tx, *asset_id)?;
    }
    tx.commit().map_err(|e| format!("Commit keywords: {e}"))
}

/// Sets or shifts capture dates. Shifting keeps each date's UTC offset.
pub fn adjust_dates(conn: &mut Connection, asset_ids: &[i64], adjustment: &DateAdjustment) -> Result<(), String> {
    if let DateAdjustment::Set { value } = adjustment {
        DateTime::parse_from_rfc3339(value).map_err(|e| format!("Invalid date {value}: {e}"))?;
    }
    let tx = conn.transaction().map_err(|e| format!("Begin date update: {e}"))?;
    for asset_id in asset_ids {
        let new_value = match adjustment {
            DateAdjustment::Set { value } => value.clone(),
            DateAdjustment::Shift { seconds } => {
                let current: Option<String> = tx
                    .query_row(
                        "SELECT COALESCE(captured_at, imported_at) FROM assets WHERE id = ?1",
                        [asset_id],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(|e| format!("Read date: {e}"))?
                    .flatten();
                let Some(date) = current.and_then(|value| DateTime::parse_from_rfc3339(&value).ok()) else {
                    continue;
                };
                (date + Duration::seconds(*seconds)).to_rfc3339()
            }
        };
        tx.execute("UPDATE assets SET captured_at = ?1 WHERE id = ?2", (&new_value, asset_id))
            .map_err(|e| format!("Update date: {e}"))?;
        fts::reindex(&tx, *asset_id)?;
    }
    tx.commit().map_err(|e| format!("Commit date update: {e}"))
}

// ---------------------------------------------------------------------------
// Insertion and deletion
// ---------------------------------------------------------------------------

/// Capture metadata stored alongside an asset.
#[derive(Default)]
pub struct CaptureInfo {
    pub captured_at: Option<String>,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub lens_model: Option<String>,
    pub f_number: Option<f64>,
    pub exposure_time: Option<f64>,
    pub iso: Option<i64>,
    pub focal_length: Option<f64>,
}

pub struct NewAsset {
    pub sha256: String,
    pub media_type: String,
    pub format: Option<String>,
    pub original_key: String,
    pub file_name: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub duration: Option<f64>,
    pub file_size: i64,
    pub capture: CaptureInfo,
    pub imported_at: String,
    pub import_id: Option<i64>,
    /// `(small, medium)` thumbnail keys, present only when the files exist.
    pub thumb_keys: Option<(String, String)>,
    pub preview_key: Option<String>,
    /// GPS coordinates read from the file.
    pub location: Option<(f64, f64)>,
    /// Whether the file was already read for coordinates (otherwise the
    /// places backfill reads it later).
    pub location_scanned: bool,
}

/// Inserts an asset and its variants in one transaction. Returns the new id.
pub fn insert(conn: &mut Connection, asset: &NewAsset) -> Result<i64, String> {
    let tx = conn.transaction().map_err(|e| format!("Begin insert: {e}"))?;
    let asset_id = insert_in(&tx, asset)?;
    tx.commit().map_err(|e| format!("Commit insert: {e}"))?;
    Ok(asset_id)
}

/// Inserts an asset and its variants inside the caller's transaction.
pub fn insert_in(tx: &Connection, asset: &NewAsset) -> Result<i64, String> {
    tx.execute(
        "INSERT INTO assets (sha256, media_type, format, original_key, file_name, width, height, duration,
           file_size, captured_at, camera_make, camera_model, lens_model, f_number, exposure_time, iso,
           focal_length, imported_at, import_id, latitude, longitude, location_scanned)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)",
        rusqlite::params![
            asset.sha256,
            asset.media_type,
            asset.format,
            asset.original_key,
            asset.file_name,
            asset.width,
            asset.height,
            asset.duration,
            asset.file_size,
            asset.capture.captured_at,
            asset.capture.camera_make,
            asset.capture.camera_model,
            asset.capture.lens_model,
            asset.capture.f_number,
            asset.capture.exposure_time,
            asset.capture.iso,
            asset.capture.focal_length,
            asset.imported_at,
            asset.import_id,
            asset.location.map(|l| l.0),
            asset.location.map(|l| l.1),
            asset.location_scanned,
        ],
    )
    .map_err(|e| format!("Insert asset: {e}"))?;
    let asset_id = tx.last_insert_rowid();

    let mut variants = vec![("original", asset.original_key.as_str())];
    if let Some((small, medium)) = &asset.thumb_keys {
        variants.push(("small_thumb", small));
        variants.push(("medium_thumb", medium));
    }
    if let Some(preview) = &asset.preview_key {
        variants.push(("preview", preview));
    }
    for (variant_type, key) in variants {
        set_variant(tx, asset_id, variant_type, key)?;
    }
    // Naming the place also indexes the asset for search.
    let named = match asset.location {
        Some((latitude, longitude)) => crate::places::assign_place(tx, asset_id, latitude, longitude)?.is_some(),
        None => false,
    };
    if !named {
        fts::reindex(tx, asset_id)?;
    }
    Ok(asset_id)
}

/// Inserts or replaces the variant of a given type.
pub fn set_variant(conn: &Connection, asset_id: i64, variant_type: &str, key: &str) -> Result<(), String> {
    conn.execute(
        "DELETE FROM asset_variants WHERE asset_id = ?1 AND variant_type = ?2",
        (asset_id, variant_type),
    )
    .map_err(|e| format!("Replace {variant_type} variant: {e}"))?;
    conn.execute(
        "INSERT INTO asset_variants (asset_id, variant_type, rel_path) VALUES (?1, ?2, ?3)",
        (asset_id, variant_type, key),
    )
    .map_err(|e| format!("Insert {variant_type} variant: {e}"))?;
    Ok(())
}

/// Moves assets to Recently Deleted. Album membership is kept so a restore
/// brings them back where they were.
pub fn soft_delete(conn: &mut Connection, asset_ids: &[i64]) -> Result<(), String> {
    set_deleted_at(conn, asset_ids, Some(Local::now().to_rfc3339()))
}

pub fn restore(conn: &mut Connection, asset_ids: &[i64]) -> Result<(), String> {
    set_deleted_at(conn, asset_ids, None)
}

fn set_deleted_at(conn: &mut Connection, asset_ids: &[i64], value: Option<String>) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| format!("Begin update: {e}"))?;
    for asset_id in asset_ids {
        tx.execute("UPDATE assets SET deleted_at = ?1 WHERE id = ?2", (&value, asset_id))
            .map_err(|e| format!("Update deleted_at: {e}"))?;
    }
    tx.commit().map_err(|e| format!("Commit update: {e}"))
}

/// How purged originals leave the library.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Disposal {
    /// Moved to the Recycle Bin / Trash (falls back to deleting when the
    /// volume has none, e.g. some network shares).
    Trash,
    /// Deleted immediately (tests).
    Delete,
}

fn dispose(path: &Path, disposal: Disposal) {
    if disposal == Disposal::Trash && trash::delete(path).is_ok() {
        return;
    }
    if let Err(err) = fs::remove_file(path) {
        if err.kind() != std::io::ErrorKind::NotFound {
            eprintln!("[purge] could not remove {}: {err}", path.display());
        }
    }
}

/// Permanently removes deleted assets: all of them, or those deleted more than
/// `retention_days` ago. Originals go through `disposal`; thumbnails and
/// previews are deleted. Files are removed only after the DB commit, so a
/// failure never leaves rows pointing to missing files. Originals referenced
/// outside the library are never touched, nor are copies on storage targets.
pub fn purge_deleted(
    conn: &mut Connection,
    root: &Path,
    purge_all: bool,
    retention_days: i64,
    disposal: Disposal,
) -> Result<u64, String> {
    let cutoff = if purge_all {
        // Every deleted_at value sorts before this.
        "9999".to_string()
    } else {
        (Local::now() - Duration::days(retention_days)).to_rfc3339()
    };
    let ids: Vec<i64> = {
        let mut stmt = conn
            .prepare("SELECT id FROM assets WHERE deleted_at IS NOT NULL AND deleted_at <= ?1")
            .map_err(|e| format!("Prepare purge list: {e}"))?;
        let rows = stmt
            .query_map([&cutoff], |row| row.get(0))
            .map_err(|e| format!("Query purge list: {e}"))?;
        rows.collect::<Result<_, _>>()
            .map_err(|e| format!("Read purge id: {e}"))?
    };
    purge(conn, root, &ids, disposal)?;
    Ok(ids.len() as u64)
}

/// Permanently removes assets (deleted or not) and their files in the
/// library, as [`purge_deleted`] does.
pub fn purge(conn: &mut Connection, root: &Path, ids: &[i64], disposal: Disposal) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| format!("Begin purge: {e}"))?;
    let mut files: Vec<(String, bool)> = Vec::new();
    for asset_id in ids {
        {
            let mut stmt = tx
                .prepare_cached("SELECT rel_path, variant_type = 'original' FROM asset_variants WHERE asset_id = ?1")
                .map_err(|e| format!("Prepare variant paths: {e}"))?;
            let rows = stmt
                .query_map([asset_id], |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)))
                .map_err(|e| format!("Query variant paths: {e}"))?;
            for file in rows {
                files.push(file.map_err(|e| format!("Read variant path: {e}"))?);
            }
        }
        for key in faces::crop_keys(&tx, *asset_id)? {
            files.push((key, false));
        }
        for table_sql in [
            "DELETE FROM face_rejections WHERE face_id IN (SELECT id FROM faces WHERE asset_id = ?1)",
            "DELETE FROM faces WHERE asset_id = ?1",
            "DELETE FROM event_assets WHERE asset_id = ?1",
            "DELETE FROM event_exclusions WHERE asset_id = ?1",
            "DELETE FROM asset_variants WHERE asset_id = ?1",
            "DELETE FROM album_assets WHERE asset_id = ?1",
            "DELETE FROM asset_keywords WHERE asset_id = ?1",
            "DELETE FROM asset_copies WHERE asset_id = ?1",
            "DELETE FROM asset_analysis WHERE asset_id = ?1",
            "DELETE FROM asset_embeddings WHERE asset_id = ?1",
            "DELETE FROM asset_fingerprints WHERE asset_id = ?1",
            "DELETE FROM duplicate_pairs WHERE a = ?1 OR b = ?1",
            "DELETE FROM duplicate_dismissals WHERE a = ?1 OR b = ?1",
            "DELETE FROM assets WHERE id = ?1",
        ] {
            tx.execute(table_sql, [asset_id])
                .map_err(|e| format!("Purge asset {asset_id}: {e}"))?;
        }
        fts::remove(&tx, *asset_id)?;
    }
    tx.commit().map_err(|e| format!("Commit purge: {e}"))?;

    for (key, is_original) in files {
        let path = storage::resolve(root, &key);
        if !path.starts_with(root) || !path.exists() {
            continue;
        }
        dispose(&path, if is_original { disposal } else { Disposal::Delete });
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::db;
    use tempfile::tempdir;

    pub fn seed(conn: &mut Connection, sha: &str, captured_at: &str, media_type: &str) -> i64 {
        insert(
            conn,
            &NewAsset {
                sha256: sha.into(),
                media_type: media_type.into(),
                format: Some("jpg".into()),
                original_key: storage::original_key(sha, "jpg").unwrap(),
                file_name: format!("{sha}.jpg"),
                width: None,
                height: None,
                duration: None,
                file_size: 1,
                capture: CaptureInfo {
                    captured_at: Some(captured_at.into()),
                    camera_make: Some("Canon".into()),
                    ..Default::default()
                },
                imported_at: "2026-01-01T00:00:00+00:00".into(),
                import_id: None,
                thumb_keys: None,
                preview_key: None,
                location: None,
                location_scanned: true,
            },
        )
        .unwrap()
    }

    fn library() -> AssetQuery {
        AssetQuery::scope(AssetScope::Library)
    }

    #[test]
    fn pages_and_navigates_in_timeline_order() -> Result<(), String> {
        let temp = tempdir().map_err(|e| e.to_string())?;
        let mut conn = db::create(temp.path())?;
        let c = seed(&mut conn, "cccc", "2024-03-01T00:00:00+00:00", "image");
        let a = seed(&mut conn, "aaaa", "2024-01-01T00:00:00+00:00", "image");
        let b = seed(&mut conn, "bbbb", "2024-02-01T00:00:00+00:00", "video");

        assert_eq!(count(&conn, &library())?, 3);
        assert_eq!(list_ids(&conn, &library(), 0, 10)?, vec![a, b, c]);
        assert_eq!(list_ids(&conn, &library(), 1, 1)?, vec![b]);
        let tiles = list_tiles(&conn, temp.path(), &library(), 0, 2)?;
        assert_eq!(tiles.iter().map(|t| t.id).collect::<Vec<_>>(), vec![a, b]);
        assert!(tiles[0].thumb_path.is_none());

        assert_eq!(
            neighbors(&conn, &library(), b)?,
            AssetNeighbors { index: Some(1), previous: Some(a), next: Some(c) }
        );
        assert_eq!(neighbors(&conn, &library(), a)?.previous, None);

        let newest = AssetQuery { newest_first: true, ..library() };
        assert_eq!(list_ids(&conn, &newest, 0, 10)?, vec![c, b, a]);
        assert_eq!(
            neighbors(&conn, &newest, b)?,
            AssetNeighbors { index: Some(1), previous: Some(c), next: Some(a) }
        );

        let videos = AssetQuery { filter: MediaFilter::Videos, ..library() };
        assert_eq!(list_ids(&conn, &videos, 0, 10)?, vec![b]);
        assert_eq!(list_ids(&conn, &AssetQuery::scope(AssetScope::Videos), 0, 10)?, vec![b]);
        Ok(())
    }

    #[test]
    fn timeline_samples_go_from_first_to_last() -> Result<(), String> {
        let temp = tempdir().map_err(|e| e.to_string())?;
        let mut conn = db::create(temp.path())?;
        for day in 1..=10 {
            let id = seed(&mut conn, &format!("{day:04x}"), &format!("2024-05-{day:02}T10:00:00+00:00"), "image");
            set_variant(&conn, id, "medium_thumb", &format!("thumbs-medium/{day:02}.jpg"))?;
        }
        seed(&mut conn, "ffff", "2023-01-01T10:00:00+00:00", "image");
        let names = |samples: Vec<TimelineSample>| -> Vec<String> {
            samples
                .iter()
                .map(|s| Path::new(&s.thumb_path).file_stem().unwrap().to_string_lossy().to_string())
                .collect()
        };
        // Oldest first even when the view shows the newest first.
        let newest = AssetQuery { newest_first: true, ..library() };
        let four = timeline_samples(&conn, temp.path(), &newest, Granularity::Month, "2024-05", 4)?;
        assert_eq!(names(four), vec!["01", "04", "07", "10"]);
        let all = timeline_samples(&conn, temp.path(), &library(), Granularity::Year, "2024", 40)?;
        assert_eq!(all.len(), 10);
        assert!(timeline_samples(&conn, temp.path(), &library(), Granularity::Year, "2023", 40)?.is_empty(), "no thumbnail");
        Ok(())
    }

    #[test]
    fn groups_timeline_by_year_month_and_day() -> Result<(), String> {
        let temp = tempdir().map_err(|e| e.to_string())?;
        let mut conn = db::create(temp.path())?;
        seed(&mut conn, "aaaa", "2023-12-31T10:00:00+00:00", "image");
        seed(&mut conn, "bbbb", "2024-02-01T10:00:00+00:00", "image");
        seed(&mut conn, "cccc", "2024-02-01T12:00:00+00:00", "image");
        seed(&mut conn, "dddd", "2024-03-05T12:00:00+00:00", "image");

        let months = timeline_groups(&conn, temp.path(), &library(), Granularity::Month, false)?;
        let summary: Vec<(&str, i64, i64)> = months
            .iter()
            .map(|g| (g.key.as_str(), g.count, g.start_index))
            .collect();
        assert_eq!(summary, vec![("2023-12", 1, 0), ("2024-02", 2, 1), ("2024-03", 1, 3)]);

        let newest = AssetQuery { newest_first: true, ..library() };
        let years = timeline_groups(&conn, temp.path(), &newest, Granularity::Year, true)?;
        assert_eq!(years.iter().map(|g| (g.key.as_str(), g.start_index)).collect::<Vec<_>>(), vec![("2024", 0), ("2023", 3)]);
        assert!(years[0].cover_path.is_none(), "no thumbnails seeded");
        assert_eq!(timeline_groups(&conn, temp.path(), &library(), Granularity::Day, false)?.len(), 3);
        Ok(())
    }

    #[test]
    fn located_items_for_the_map() -> Result<(), String> {
        let temp = tempdir().map_err(|e| e.to_string())?;
        let mut conn = db::create(temp.path())?;
        let paris = seed(&mut conn, "aaaa", "2024-05-01T10:00:00+02:00", "image");
        let hidden = seed(&mut conn, "bbbb", "2024-05-02T10:00:00+02:00", "image");
        seed(&mut conn, "cccc", "2024-05-03T10:00:00+02:00", "image");
        for id in [paris, hidden] {
            conn.execute("UPDATE assets SET latitude = 48.86, longitude = 2.35 WHERE id = ?1", [id])
                .map_err(|e| e.to_string())?;
        }
        set_flag(&mut conn, &[hidden], Flag::Hidden, true)?;
        let found = located(&conn, temp.path(), &library())?;
        assert_eq!(found.iter().map(|a| (a.id, a.latitude, a.longitude)).collect::<Vec<_>>(), vec![(paris, 48.86, 2.35)]);
        // A group picked on the map: only its items, still without hidden ones.
        let group = AssetQuery { only_ids: Some(vec![paris, hidden]), ..library() };
        assert_eq!(list_ids(&conn, &group, 0, 10)?, vec![paris]);
        assert_eq!(count(&conn, &AssetQuery { only_ids: Some(vec![]), ..library() })?, 0);
        Ok(())
    }

    #[test]
    fn favorites_hidden_search_and_keywords() -> Result<(), String> {
        let temp = tempdir().map_err(|e| e.to_string())?;
        let mut conn = db::create(temp.path())?;
        let a = seed(&mut conn, "aaaa", "2024-05-01T10:00:00+02:00", "image");
        let b = seed(&mut conn, "bbbb", "2023-01-01T10:00:00+00:00", "image");

        set_flag(&mut conn, &[a], Flag::Favorite, true)?;
        assert_eq!(list_ids(&conn, &AssetQuery::scope(AssetScope::Favorites), 0, 10)?, vec![a]);

        set_flag(&mut conn, &[b], Flag::Hidden, true)?;
        assert_eq!(list_ids(&conn, &library(), 0, 10)?, vec![a]);
        assert_eq!(list_ids(&conn, &AssetQuery::scope(AssetScope::Hidden), 0, 10)?, vec![b]);
        set_flag(&mut conn, &[b], Flag::Hidden, false)?;

        fn search_in(conn: &Connection, text: &str) -> Result<Vec<i64>, String> {
            list_ids(conn, &AssetQuery { search: Some(text.into()), ..library() }, 0, 10)
        }
        assert_eq!(search_in(&conn, "may 2024")?, vec![a]);
        assert_eq!(search_in(&conn, "canon")?, vec![b, a]);
        assert_eq!(search_in(&conn, "bbbb")?, vec![b]);

        update_info(&conn, b, Some("  Beach day ".into()), Some("".into()))?;
        update_keywords(&mut conn, &[a, b], &["Family".into(), " ".into()], false)?;
        update_keywords(&mut conn, &[a], &["Holidays".into()], true)?;
        assert_eq!(search_in(&conn, "beach")?, vec![b]);
        assert_eq!(search_in(&conn, "famil")?, vec![b]);
        assert_eq!(search_in(&conn, "holiday")?, vec![a]);
        assert_eq!(list_keywords(&conn)?, vec!["Family".to_string(), "Holidays".to_string()]);

        let asset = get(&conn, temp.path(), b)?.unwrap();
        assert_eq!(asset.title.as_deref(), Some("Beach day"));
        assert_eq!(asset.caption, None);
        assert_eq!(asset.keywords, vec!["Family".to_string()]);

        // Content matches are added to the text matches, within the scope.
        let content = |text: &str, ids: Vec<i64>| AssetQuery { search: Some(text.into()), content_matches: Some(ids), ..library() };
        assert_eq!(list_ids(&conn, &content("holiday", vec![b]), 0, 10)?, vec![b, a]);
        assert_eq!(list_ids(&conn, &content("sunset", vec![a]), 0, 10)?, vec![a]);
        assert_eq!(count(&conn, &content("sunset", vec![]))?, 0);
        set_flag(&mut conn, &[a], Flag::Hidden, true)?;
        assert_eq!(list_ids(&conn, &content("sunset", vec![a, b]), 0, 10)?, vec![b], "hidden items stay hidden");
        Ok(())
    }

    #[test]
    fn adjusts_capture_dates() -> Result<(), String> {
        let temp = tempdir().map_err(|e| e.to_string())?;
        let mut conn = db::create(temp.path())?;
        let a = seed(&mut conn, "aaaa", "2024-05-01T10:00:00+02:00", "image");
        adjust_dates(&mut conn, &[a], &DateAdjustment::Shift { seconds: 3600 })?;
        assert_eq!(get(&conn, temp.path(), a)?.unwrap().captured_at.as_deref(), Some("2024-05-01T11:00:00+02:00"));
        adjust_dates(&mut conn, &[a], &DateAdjustment::Set { value: "2020-01-02T03:04:05+00:00".into() })?;
        assert_eq!(get(&conn, temp.path(), a)?.unwrap().captured_at.as_deref(), Some("2020-01-02T03:04:05+00:00"));
        assert!(adjust_dates(&mut conn, &[a], &DateAdjustment::Set { value: "yesterday".into() }).is_err());
        Ok(())
    }

    #[test]
    fn delete_restore_and_purge() -> Result<(), String> {
        let temp = tempdir().map_err(|e| e.to_string())?;
        let root = temp.path();
        storage::ensure_layout(root)?;
        let mut conn = db::create(root)?;
        let a = seed(&mut conn, "aaaa", "2024-01-01T00:00:00+00:00", "image");
        let b = seed(&mut conn, "bbbb", "2024-02-01T00:00:00+00:00", "image");
        let original = storage::resolve_for_write(root, &storage::original_key("aaaa", "jpg")?)?;
        fs::write(&original, b"x").map_err(|e| e.to_string())?;
        conn.execute("INSERT INTO albums (id, name) VALUES (1, 'Trip')", [])
            .map_err(|e| e.to_string())?;
        conn.execute("INSERT INTO album_assets (album_id, asset_id) VALUES (1, ?1)", [a])
            .map_err(|e| e.to_string())?;
        let album = AssetQuery::scope(AssetScope::Album { album_id: 1 });
        let deleted = AssetQuery::scope(AssetScope::Deleted);

        soft_delete(&mut conn, &[a])?;
        assert_eq!(list_ids(&conn, &library(), 0, 10)?, vec![b]);
        assert_eq!(list_ids(&conn, &deleted, 0, 10)?, vec![a]);
        assert_eq!(count(&conn, &album)?, 0);
        assert_eq!(neighbors(&conn, &deleted, a)?.index, Some(0));

        restore(&mut conn, &[a])?;
        assert_eq!(count(&conn, &album)?, 1);

        soft_delete(&mut conn, &[a])?;
        assert_eq!(purge_deleted(&mut conn, root, false, 30, Disposal::Delete)?, 0);
        assert_eq!(purge_deleted(&mut conn, root, true, 30, Disposal::Delete)?, 1);
        assert!(get(&conn, root, a)?.is_none());
        assert!(!original.exists());
        let indexed: i64 = conn
            .query_row("SELECT COUNT(*) FROM assets_fts", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        assert_eq!(indexed, 1);
        Ok(())
    }
}
