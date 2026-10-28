//! Album queries.

use chrono::Local;
use rusqlite::{Connection, OptionalExtension};

use crate::models::AlbumSummary;

pub fn list(conn: &Connection) -> Result<Vec<AlbumSummary>, String> {
    let mut stmt = conn
        .prepare(
            "
            SELECT al.id, al.name, al.created_at, COUNT(a.id)
            FROM albums al
            LEFT JOIN album_assets aa ON aa.album_id = al.id
            LEFT JOIN assets a ON a.id = aa.asset_id AND a.deleted_at IS NULL AND a.hidden = 0
            GROUP BY al.id
            ORDER BY al.created_at DESC, al.id DESC
            ",
        )
        .map_err(|e| format!("Prepare list albums: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(AlbumSummary {
                id: row.get(0)?,
                name: row.get(1)?,
                created_at: row.get(2)?,
                asset_count: row.get(3)?,
            })
        })
        .map_err(|e| format!("Query albums: {e}"))?;
    rows.collect::<Result<_, _>>()
        .map_err(|e| format!("Read album row: {e}"))
}

pub fn create(conn: &Connection, name: &str) -> Result<AlbumSummary, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Album name is empty".into());
    }
    let created_at = Local::now().to_rfc3339();
    conn.execute(
        "INSERT INTO albums (name, created_at) VALUES (?1, ?2)",
        (name, &created_at),
    )
    .map_err(|e| format!("Insert album: {e}"))?;
    Ok(AlbumSummary {
        id: conn.last_insert_rowid(),
        name: name.to_string(),
        created_at: Some(created_at),
        asset_count: 0,
    })
}

/// Id of the album with this exact name, created if missing.
pub fn find_or_create(conn: &Connection, name: &str) -> Result<i64, String> {
    let existing: Option<i64> = conn
        .query_row("SELECT id FROM albums WHERE name = ?1 ORDER BY id LIMIT 1", [name.trim()], |row| row.get(0))
        .optional()
        .map_err(|e| format!("Find album: {e}"))?;
    match existing {
        Some(id) => Ok(id),
        None => create(conn, name).map(|album| album.id),
    }
}

pub fn rename(conn: &Connection, album_id: i64, name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Album name is empty".into());
    }
    conn.execute("UPDATE albums SET name = ?1 WHERE id = ?2", (name, album_id))
        .map_err(|e| format!("Rename album: {e}"))?;
    Ok(())
}

pub fn delete(conn: &mut Connection, album_id: i64) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| format!("Begin delete album: {e}"))?;
    tx.execute("DELETE FROM album_assets WHERE album_id = ?1", [album_id])
        .map_err(|e| format!("Delete album assets: {e}"))?;
    tx.execute("DELETE FROM albums WHERE id = ?1", [album_id])
        .map_err(|e| format!("Delete album: {e}"))?;
    tx.commit().map_err(|e| format!("Commit delete album: {e}"))
}

/// Adds assets to an album; returns how many were not already in it.
pub fn add_assets(conn: &mut Connection, album_id: i64, asset_ids: &[i64]) -> Result<u64, String> {
    change_membership(
        conn,
        "INSERT OR IGNORE INTO album_assets (album_id, asset_id) VALUES (?1, ?2)",
        album_id,
        asset_ids,
    )
}

/// Removes assets from an album; returns how many were in it.
pub fn remove_assets(conn: &mut Connection, album_id: i64, asset_ids: &[i64]) -> Result<u64, String> {
    change_membership(
        conn,
        "DELETE FROM album_assets WHERE album_id = ?1 AND asset_id = ?2",
        album_id,
        asset_ids,
    )
}

fn change_membership(
    conn: &mut Connection,
    sql: &str,
    album_id: i64,
    asset_ids: &[i64],
) -> Result<u64, String> {
    let tx = conn.transaction().map_err(|e| format!("Begin album update: {e}"))?;
    let mut changed = 0u64;
    {
        let mut stmt = tx.prepare(sql).map_err(|e| format!("Prepare album update: {e}"))?;
        for asset_id in asset_ids {
            changed += stmt
                .execute((album_id, asset_id))
                .map_err(|e| format!("Update album: {e}"))? as u64;
        }
    }
    tx.commit().map_err(|e| format!("Commit album update: {e}"))?;
    Ok(changed)
}
