//! Full-text search index (SQLite FTS5) over asset metadata.
//!
//! `assets_fts` uses the asset id as rowid and is maintained by the
//! application: call [`reindex`] after any change to searchable fields.

use chrono::DateTime;
use rusqlite::{Connection, OptionalExtension};

pub const CREATE_TABLE: &str = "
    CREATE VIRTUAL TABLE IF NOT EXISTS assets_fts USING fts5(
      file_name, title, caption, keywords, camera, dates, places,
      tokenize = 'unicode61 remove_diacritics 2'
    );";

/// Searchable words for a capture date: year and English month name.
fn date_words(captured_at: Option<&str>) -> String {
    captured_at
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map(|date| date.format("%Y %B").to_string())
        .unwrap_or_default()
}

pub fn reindex(conn: &Connection, asset_id: i64) -> Result<(), String> {
    remove(conn, asset_id)?;
    let row = conn
        .query_row(
            "SELECT a.file_name, a.title, a.caption,
                    TRIM(COALESCE(a.camera_make, '') || ' ' || COALESCE(a.camera_model, '') || ' ' || COALESCE(a.lens_model, '')),
                    a.captured_at,
                    (SELECT group_concat(k.name, ' ') FROM asset_keywords ak
                       JOIN keywords k ON k.id = ak.keyword_id WHERE ak.asset_id = a.id),
                    (SELECT p.name || ' ' || p.country_code || ' ' || COALESCE(p.country_names, '')
                       FROM places p WHERE p.id = a.place_id)
             FROM assets a WHERE a.id = ?1",
            [asset_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                ))
            },
        )
        .optional()
        .map_err(|e| format!("Read searchable fields: {e}"))?;
    let Some((file_name, title, caption, camera, captured_at, keywords, places)) = row else {
        return Ok(());
    };
    conn.prepare_cached(
        "INSERT INTO assets_fts (rowid, file_name, title, caption, keywords, camera, dates, places)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )
    .and_then(|mut stmt| {
        stmt.execute(rusqlite::params![
            asset_id,
            file_name,
            title.unwrap_or_default(),
            caption.unwrap_or_default(),
            keywords.unwrap_or_default(),
            camera,
            date_words(captured_at.as_deref()),
            places.unwrap_or_default(),
        ])
    })
    .map_err(|e| format!("Index asset {asset_id}: {e}"))?;
    Ok(())
}

pub fn remove(conn: &Connection, asset_id: i64) -> Result<(), String> {
    conn.prepare_cached("DELETE FROM assets_fts WHERE rowid = ?1")
        .and_then(|mut stmt| stmt.execute([asset_id]))
        .map_err(|e| format!("Unindex asset {asset_id}: {e}"))?;
    Ok(())
}

pub fn reindex_all(conn: &Connection) -> Result<(), String> {
    let ids: Vec<i64> = {
        let mut stmt = conn
            .prepare("SELECT id FROM assets")
            .map_err(|e| format!("List assets to index: {e}"))?;
        let rows = stmt
            .query_map([], |row| row.get(0))
            .map_err(|e| format!("List assets to index: {e}"))?;
        rows.collect::<Result<_, _>>()
            .map_err(|e| format!("List assets to index: {e}"))?
    };
    for id in ids {
        reindex(conn, id)?;
    }
    Ok(())
}

/// Turns free text into an FTS5 query: every word must match as a prefix.
/// Returns `None` when the input has no searchable words.
pub fn match_expression(input: &str) -> Option<String> {
    let terms: Vec<String> = input
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| format!("\"{word}\"*"))
        .collect();
    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_prefix_queries_from_free_text() {
        assert_eq!(match_expression("IMG_12 \"canon\""), Some("\"IMG\"* \"12\"* \"canon\"*".into()));
        assert_eq!(match_expression("  -- "), None);
    }

    #[test]
    fn date_words_use_year_and_month_name() {
        assert_eq!(date_words(Some("2024-05-01T10:00:00+02:00")), "2024 May");
        assert_eq!(date_words(None), "");
    }
}
