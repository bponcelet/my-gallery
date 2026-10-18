//! Trips: consecutive events away from home over several days ("Weekend in
//! Annecy", "Trip to Indonesia"). Home is the place with photos on the most
//! days; trips need GPS data.

use chrono::Local;
use rusqlite::Connection;
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use crate::{places::haversine_km, storage};

/// Events this far from home are away.
const AWAY_KM: f64 = 100.0;
/// Longer breaks between away events end a trip.
const MAX_GAP_SECS: i64 = 36 * 3600;
const MIN_TRIP_EVENTS: usize = 2;
/// The trip is named after its main place when it has this share of the
/// located photos, else after the country.
const MAIN_PLACE_SHARE: f64 = 0.5;

#[derive(Debug, Clone)]
pub struct TripEvent {
    pub id: i64,
    pub start: i64,
    pub end: i64,
    pub start_at: String,
    pub end_at: String,
    pub location: Option<(f64, f64)>,
}

/// Groups time-sorted events into trips (indexes). Events without location
/// can sit inside a trip but do not start or end one.
pub fn detect(events: &[TripEvent], home: (f64, f64)) -> Vec<Vec<usize>> {
    let away = |event: &TripEvent| event.location.map(|(lat, lon)| haversine_km(lat, lon, home.0, home.1) >= AWAY_KM);
    let mut trips = Vec::new();
    let mut run: Vec<usize> = Vec::new();
    let close = |run: &mut Vec<usize>, trips: &mut Vec<Vec<usize>>| {
        while run.last().is_some_and(|&i| away(&events[i]).is_none()) {
            run.pop();
        }
        if run.len() >= MIN_TRIP_EVENTS {
            let (first, last) = (&events[run[0]], &events[run[run.len() - 1]]);
            if first.start_at.get(..10) != last.end_at.get(..10) {
                trips.push(std::mem::take(run));
            }
        }
        run.clear();
    };
    for (index, event) in events.iter().enumerate() {
        let state = away(event);
        if let Some(&last) = run.last() {
            if state == Some(false) || event.start - events[last].end > MAX_GAP_SECS {
                close(&mut run, &mut trips);
            }
        }
        if state == Some(true) || (!run.is_empty() && state.is_none()) {
            run.push(index);
        }
    }
    close(&mut run, &mut trips);
    trips
}

/// Where the library's photos were taken on the most days.
fn home(conn: &Connection) -> Result<Option<(f64, f64)>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT pl.latitude, pl.longitude FROM assets a JOIN places pl ON pl.id = a.place_id
             WHERE a.deleted_at IS NULL AND a.hidden = 0 AND pl.latitude IS NOT NULL
             GROUP BY a.place_id
             ORDER BY COUNT(DISTINCT substr(COALESCE(a.captured_at, a.imported_at), 1, 10)) DESC, COUNT(*) DESC
             LIMIT 1",
        )
        .map_err(|e| format!("Find home: {e}"))?;
    let mut rows = stmt.query([]).map_err(|e| format!("Find home: {e}"))?;
    match rows.next().map_err(|e| format!("Find home: {e}"))? {
        Some(row) => Ok(Some((row.get(0).map_err(|e| e.to_string())?, row.get(1).map_err(|e| e.to_string())?))),
        None => Ok(None),
    }
}

fn load_events(conn: &Connection) -> Result<Vec<TripEvent>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT e.id, e.start_at, e.end_at, AVG(a.latitude), AVG(a.longitude)
             FROM events e JOIN event_assets ea ON ea.event_id = e.id JOIN assets a ON a.id = ea.asset_id
             GROUP BY e.id",
        )
        .map_err(|e| format!("Read events: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<f64>>(3)?,
                row.get::<_, Option<f64>>(4)?,
            ))
        })
        .map_err(|e| format!("Read events: {e}"))?;
    let mut events = Vec::new();
    for row in rows {
        let (id, start_at, end_at, latitude, longitude) = row.map_err(|e| format!("Read events: {e}"))?;
        let (Some(start), Some(end)) = (super::parse_time(&start_at), super::parse_time(&end_at)) else { continue };
        events.push(TripEvent { id, start, end, start_at, end_at, location: latitude.zip(longitude) });
    }
    events.sort_by_key(|event| (event.start, event.id));
    Ok(events)
}

/// Main place (or none) and country of a trip's photos.
fn trip_place(conn: &Connection, event_ids: &[i64]) -> Result<(Option<i64>, Option<String>), String> {
    let ids = serde_json::to_string(event_ids).map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare(
            "SELECT a.place_id, pl.country_code, COUNT(*) FROM event_assets ea
             JOIN assets a ON a.id = ea.asset_id JOIN places pl ON pl.id = a.place_id
             WHERE ea.event_id IN (SELECT value FROM json_each(?1))
             GROUP BY a.place_id ORDER BY COUNT(*) DESC, a.place_id",
        )
        .map_err(|e| format!("Read trip places: {e}"))?;
    let rows: Vec<(i64, Option<String>, i64)> = stmt
        .query_map([ids], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .map_err(|e| format!("Read trip places: {e}"))?
        .collect::<Result<_, _>>()
        .map_err(|e| format!("Read trip places: {e}"))?;
    let total: i64 = rows.iter().map(|r| r.2).sum();
    let mut by_country: HashMap<String, i64> = HashMap::new();
    for (_, country, count) in &rows {
        if let Some(country) = country {
            *by_country.entry(country.clone()).or_default() += count;
        }
    }
    let country = by_country.into_iter().max_by_key(|(code, count)| (*count, std::cmp::Reverse(code.clone()))).map(|(c, _)| c);
    let main = rows.first().filter(|r| total > 0 && r.2 as f64 / total as f64 >= MAIN_PLACE_SHARE).map(|r| r.0);
    Ok((main, country))
}

/// Rebuilds trips from the current events, keeping the id and user title of
/// the old trip sharing most events.
pub fn rebuild(conn: &mut Connection) -> Result<(), String> {
    let home = home(conn)?;
    let events = load_events(conn)?;
    let found: Vec<Vec<i64>> = match home {
        Some(home) => detect(&events, home).into_iter().map(|trip| trip.iter().map(|&i| events[i].id).collect()).collect(),
        None => Vec::new(),
    };
    let by_id: HashMap<i64, &TripEvent> = events.iter().map(|e| (e.id, e)).collect();
    let tx = conn.transaction().map_err(|e| format!("Begin trips: {e}"))?;
    let old: HashMap<i64, i64> = {
        let mut stmt = tx.prepare("SELECT event_id, trip_id FROM trip_events").map_err(|e| format!("Read trips: {e}"))?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).map_err(|e| format!("Read trips: {e}"))?;
        rows.collect::<Result<_, _>>().map_err(|e| format!("Read trips: {e}"))?
    };
    tx.execute("DELETE FROM trip_events", []).map_err(|e| format!("Clear trips: {e}"))?;
    let mut reused = HashSet::new();
    for event_ids in &found {
        let mut overlaps: HashMap<i64, usize> = HashMap::new();
        for id in event_ids {
            if let Some(&trip) = old.get(id) {
                *overlaps.entry(trip).or_default() += 1;
            }
        }
        let previous = overlaps
            .into_iter()
            .filter(|&(trip, count)| count * 2 >= event_ids.len() && !reused.contains(&trip))
            .max_by_key(|&(trip, count)| (count, -trip))
            .map(|(trip, _)| trip);
        let (place_id, country) = trip_place(&tx, event_ids)?;
        let first = by_id[&event_ids[0]];
        let last = by_id[&event_ids[event_ids.len() - 1]];
        let trip_id = match previous {
            Some(trip) => {
                tx.execute(
                    "UPDATE trips SET place_id = ?1, country_code = ?2, start_at = ?3, end_at = ?4 WHERE id = ?5",
                    (place_id, &country, &first.start_at, &last.end_at, trip),
                )
                .map_err(|e| format!("Update trip: {e}"))?;
                trip
            }
            None => {
                tx.execute(
                    "INSERT INTO trips (place_id, country_code, start_at, end_at, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                    (place_id, &country, &first.start_at, &last.end_at, Local::now().to_rfc3339()),
                )
                .map_err(|e| format!("Create trip: {e}"))?;
                tx.last_insert_rowid()
            }
        };
        reused.insert(trip_id);
        for id in event_ids {
            tx.execute("INSERT INTO trip_events (trip_id, event_id) VALUES (?1, ?2)", (trip_id, id))
                .map_err(|e| format!("Store trip: {e}"))?;
        }
    }
    tx.execute("DELETE FROM trips WHERE id NOT IN (SELECT trip_id FROM trip_events)", [])
        .map_err(|e| format!("Remove old trips: {e}"))?;
    tx.commit().map_err(|e| format!("Commit trips: {e}"))
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct TripSummary {
    pub id: i64,
    /// User title; otherwise "Weekend in …" / "Trip to …" composed by the UI.
    pub title: Option<String>,
    pub place_name: Option<String>,
    pub country_code: Option<String>,
    pub start_at: String,
    pub end_at: String,
    pub asset_count: i64,
    pub event_count: i64,
    pub cover_path: Option<String>,
    pub cover_version: i64,
}

/// Trips, newest first; the cover is the cover of their largest event.
pub fn list(conn: &Connection, root: &Path) -> Result<Vec<TripSummary>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT t.id, t.title, p.name, t.country_code, t.start_at, t.end_at,
                    (SELECT SUM(e.asset_count) FROM trip_events te JOIN events e ON e.id = te.event_id WHERE te.trip_id = t.id),
                    (SELECT COUNT(*) FROM trip_events te WHERE te.trip_id = t.id),
                    v.rel_path, COALESCE(a.thumb_version, 0)
             FROM trips t
             LEFT JOIN places p ON p.id = t.place_id
             LEFT JOIN events cover ON cover.id = (
               SELECT e.id FROM trip_events te JOIN events e ON e.id = te.event_id
               WHERE te.trip_id = t.id ORDER BY e.asset_count DESC LIMIT 1)
             LEFT JOIN assets a ON a.id = cover.cover_asset_id
             LEFT JOIN asset_variants v ON v.asset_id = cover.cover_asset_id AND v.variant_type = 'medium_thumb'
             ORDER BY t.start_at DESC",
        )
        .map_err(|e| format!("List trips: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(TripSummary {
                id: row.get(0)?,
                title: row.get(1)?,
                place_name: row.get(2)?,
                country_code: row.get(3)?,
                start_at: row.get(4)?,
                end_at: row.get(5)?,
                asset_count: row.get::<_, Option<i64>>(6)?.unwrap_or(0),
                event_count: row.get(7)?,
                cover_path: row
                    .get::<_, Option<String>>(8)?
                    .map(|key| storage::path_string(&storage::resolve(root, &key))),
                cover_version: row.get(9)?,
            })
        })
        .map_err(|e| format!("List trips: {e}"))?;
    rows.collect::<Result<_, _>>().map_err(|e| format!("List trips: {e}"))
}

pub fn rename(conn: &Connection, trip_id: i64, title: Option<&str>) -> Result<(), String> {
    let title = title.map(str::trim).filter(|t| !t.is_empty());
    conn.execute("UPDATE trips SET title = ?1 WHERE id = ?2", (title, trip_id))
        .map(|_| ())
        .map_err(|e| format!("Rename trip: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;
    const HOME: (f64, f64) = (50.85, 4.35); // Brussels
    const ANNECY: Option<(f64, f64)> = Some((45.90, 6.13));

    fn event(id: i64, day: i64, location: Option<(f64, f64)>) -> TripEvent {
        let start = 1_717_200_000 + day * DAY;
        let date = |t: i64| chrono::DateTime::from_timestamp(t, 0).unwrap().format("%Y-%m-%dT%H:%M:%S+00:00").to_string();
        TripEvent { id, start, end: start + 3 * 3600, start_at: date(start), end_at: date(start + 3 * 3600), location }
    }

    #[test]
    fn consecutive_days_away_form_a_trip() {
        let events = vec![
            event(1, 0, Some(HOME)),
            event(2, 1, ANNECY),
            event(3, 2, None), // no GPS, inside the trip
            event(4, 3, ANNECY),
            event(5, 4, Some(HOME)),
            event(6, 10, ANNECY), // a single day away: not a trip
            event(7, 20, ANNECY),
            event(8, 25, ANNECY), // five days later: too long a break
            event(9, 26, None),   // trailing event without GPS is left out
        ];
        let trips = detect(&events, HOME);
        let ids: Vec<Vec<i64>> = trips.iter().map(|t| t.iter().map(|&i| events[i].id).collect()).collect();
        assert_eq!(ids, vec![vec![2, 3, 4]]);
    }
}
