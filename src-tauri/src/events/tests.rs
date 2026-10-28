use super::*;
use crate::{
    assets::{self, tests::seed, Disposal},
    db,
    models::{AssetQuery, AssetScope},
};
use rusqlite::OptionalExtension;
use tempfile::tempdir;

fn item(asset_id: i64, time: i64, location: Option<(f64, f64)>) -> Item {
    Item { asset_id, time, captured_at: String::new(), location, place_id: None }
}

const HOUR: i64 = 3600;

#[test]
fn splits_on_long_gaps_and_far_places() {
    let brussels = Some((50.85, 4.35));
    let paris = Some((48.86, 2.35));
    let mut items = Vec::new();
    // Morning in Brussels: 6 photos a few minutes apart.
    items.extend((0..6).map(|i| item(i, i * 300, brussels)));
    // 90 minutes later in Paris: a new event (far away).
    items.extend((6..12).map(|i| item(i, 2 * HOUR + i * 300, paris)));
    // 2 hours later, same place: same event.
    items.extend((12..14).map(|i| item(i, 5 * HOUR + i * 60, paris)));
    // The next day, only 3 photos: too few for an event.
    items.extend((14..17).map(|i| item(i, 30 * HOUR + i * 60, paris)));
    let groups = segment(&items);
    assert_eq!(groups, vec![(0..6).collect::<Vec<_>>(), (6..14).collect::<Vec<_>>()]);
}

#[test]
fn parses_dates_with_and_without_offset() {
    assert_eq!(parse_time("2024-05-01T10:00:00+02:00"), Some(1_714_550_400));
    assert_eq!(parse_time("2024-05-01T08:00:00"), Some(1_714_550_400));
    assert_eq!(parse_time("2024-05-01T08:00:00.123"), Some(1_714_550_400));
    assert_eq!(parse_time("May 1st"), None);
}

#[test]
fn kinds_must_stand_out() {
    let unit = |values: &[f32]| {
        let mut vector = vec![0f32; EMBEDDING_DIM];
        vector[..values.len()].copy_from_slice(values);
        normalize(&mut vector);
        vector
    };
    let kinds = vec![("beach", unit(&[1.0, 0.0, 0.0])), ("snow", unit(&[0.0, 1.0, 0.0])), ("city", unit(&[0.0, 0.0, 1.0]))];
    assert_eq!(classify(&unit(&[0.9, 0.1, 0.1]), &kinds), Some("beach"));
    assert_eq!(classify(&unit(&[1.0, 1.0, 1.0]), &kinds), None, "no kind stands out");
}

#[test]
fn events_are_rebuilt_and_keep_user_titles() -> Result<(), String> {
    let temp = tempdir().map_err(|e| e.to_string())?;
    let root = temp.path();
    let mut conn = db::create(root)?;
    let settings = Settings::default();
    let models = root.join("no-models");
    let photo = |conn: &mut Connection, n: u32, time: &str| seed(conn, &format!("{n:04x}{}", "cd".repeat(30)), time, "image");
    let party: Vec<i64> = (0..5).map(|i| photo(&mut conn, i, &format!("2024-05-01T18:{:02}:00+02:00", i * 10))).collect();
    let lonely = photo(&mut conn, 99, "2024-05-03T12:00:00+02:00");

    assert!(refresh(&mut conn, &models, &settings)?);
    assert!(!refresh(&mut conn, &models, &settings)?, "nothing changed");
    let events = list(&conn, root)?;
    assert_eq!(events.len(), 1);
    let event = &events[0];
    assert_eq!((event.asset_count, event.start_at.as_str(), event.end_at.as_str()), (5, "2024-05-01T18:00:00+02:00", "2024-05-01T18:40:00+02:00"));
    assert_eq!(event.kind, None, "kinds need content search");

    rename(&conn, event.id, Some(" Emma's birthday "))?;
    // More photos of the party: same event, title kept.
    photo(&mut conn, 5, "2024-05-01T19:30:00+02:00");
    assert!(refresh(&mut conn, &models, &settings)?);
    let events = list(&conn, root)?;
    assert_eq!((events[0].id, events[0].title.as_deref(), events[0].asset_count), (event.id, Some("Emma's birthday"), 6));

    let scope = AssetQuery::scope(AssetScope::Event { event_id: event.id });
    let ids = assets::list_ids(&conn, &scope, 0, 10)?;
    assert_eq!(ids.len(), 6);
    assert!(party.iter().all(|id| ids.contains(id)) && !ids.contains(&lonely));

    // Deleting photos shrinks the event, then removes it.
    assets::soft_delete(&mut conn, &party)?;
    assets::purge_deleted(&mut conn, root, true, 30, Disposal::Delete)?;
    assert!(refresh(&mut conn, &models, &settings)?);
    assert!(list(&conn, root)?.is_empty());
    rename(&conn, event.id, None)?;
    Ok(())
}

fn library() -> (tempfile::TempDir, Connection) {
    let temp = tempdir().unwrap();
    let conn = db::create(temp.path()).unwrap();
    (temp, conn)
}

/// `count` photos 10 minutes apart from `start` (`YYYY-MM-DDTHH`), numbered from `first`.
fn burst(conn: &mut Connection, first: u32, count: u32, start: &str) -> Vec<i64> {
    (0..count)
        .map(|i| seed(conn, &format!("{:04x}{}", first + i, "ef".repeat(30)), &format!("{start}:{:02}:00+00:00", i * 10 % 60), "image"))
        .collect()
}

fn event_of(conn: &Connection, asset_id: i64) -> Option<i64> {
    conn.query_row("SELECT event_id FROM event_assets WHERE asset_id = ?1", [asset_id], |r| r.get(0)).optional().unwrap()
}

#[test]
fn edits_survive_rebuilds() -> Result<(), String> {
    let (temp, mut conn) = library();
    let (settings, models) = (Settings::default(), temp.path().join("no-models"));
    let morning = burst(&mut conn, 0, 6, "2024-05-01T08");
    let evening = burst(&mut conn, 100, 6, "2024-05-01T20");
    refresh(&mut conn, &models, &settings)?;
    let (a, b) = (event_of(&conn, morning[0]).unwrap(), event_of(&conn, evening[0]).unwrap());
    assert_ne!(a, b);

    // Merge the two parts of the day.
    rename(&conn, b, Some("Evening"))?;
    let merged = merge(&mut conn, &[a, b])?;
    assert_eq!(merged, a);
    refresh(&mut conn, &models, &settings)?;
    let events = list(&conn, temp.path())?;
    assert_eq!(events.len(), 1);
    assert_eq!((events[0].asset_count, events[0].title.as_deref(), events[0].manual), (12, Some("Evening"), true));

    // Split it again at the first evening photo.
    let second = split(&mut conn, merged, evening[0])?;
    assert!(split(&mut conn, merged, morning[0]).is_err(), "cannot split at the first photo");
    refresh(&mut conn, &models, &settings)?;
    assert_eq!(event_of(&conn, morning[5]), Some(merged));
    assert_eq!(event_of(&conn, evening[0]), Some(second));

    // Removed photos stay out of events, even after a rebuild.
    remove_assets(&mut conn, second, &evening[..2])?;
    burst(&mut conn, 200, 1, "2024-05-02T09"); // any library change
    refresh(&mut conn, &models, &settings)?;
    assert_eq!(event_of(&conn, evening[0]), None);
    assert_eq!(event_of(&conn, evening[2]), Some(second));
    assert_eq!(list(&conn, temp.path())?.iter().find(|e| e.id == second).unwrap().asset_count, 4);
    Ok(())
}

#[test]
fn events_on_a_birthday_name_the_person() -> Result<(), String> {
    let (temp, mut conn) = library();
    let party = burst(&mut conn, 0, 5, "2024-05-12T15");
    let root = temp.path();
    let sha = format!("{:04x}{}", 0, "ef".repeat(30));
    let face = crate::faces::FoundFace {
        x: 0.1, y: 0.1, width: 0.2, height: 0.2, score: 0.95,
        embedding: vec![1.0; 128], crop: image::DynamicImage::new_rgb8(4, 4),
    };
    crate::faces::store_faces(&conn, root, party[0], &sha, &[face])?;
    let face_id: i64 = conn.query_row("SELECT id FROM faces", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    let emma = crate::faces::name_face(&mut conn, face_id, "Emma")?;
    refresh(&mut conn, &root.join("no-models"), &Settings::default())?;
    assert_eq!(list(&conn, root)?[0].birthday_of, None);

    crate::faces::set_birthday(&conn, emma, Some("2017-05-12"))?;
    assert_eq!(list(&conn, root)?[0].birthday_of.as_deref(), Some("Emma"));
    crate::faces::set_birthday(&conn, emma, Some("--05-13"))?;
    assert_eq!(list(&conn, root)?[0].birthday_of, None, "another day");
    assert!(crate::faces::set_birthday(&conn, emma, Some("2017-02-30")).is_err());
    assert!(crate::faces::set_birthday(&conn, emma, Some("--02-29")).is_ok());
    crate::faces::set_birthday(&conn, emma, None)?;
    Ok(())
}

#[test]
fn trips_away_from_home() -> Result<(), String> {
    let (temp, mut conn) = library();
    conn.execute_batch(
        "INSERT INTO places (id, name, country_code, latitude, longitude) VALUES
           (1, 'Brussels', 'BE', 50.85, 4.35), (2, 'Annecy', 'FR', 45.90, 6.13);",
    )
    .map_err(|e| e.to_string())?;
    let place = |conn: &mut Connection, ids: &[i64], place: i64| {
        let (lat, lon) = if place == 1 { (50.85, 4.35) } else { (45.90, 6.13) };
        for id in ids {
            conn.execute("UPDATE assets SET place_id = ?1, latitude = ?2, longitude = ?3 WHERE id = ?4", (place, lat, lon, id))
                .unwrap();
        }
    };
    // Home on three days, then Saturday and Sunday in Annecy.
    for (n, day) in ["2024-05-01", "2024-05-08", "2024-05-15"].iter().enumerate() {
        let ids = burst(&mut conn, 10 * n as u32, 5, &format!("{day}T10"));
        place(&mut conn, &ids, 1);
    }
    let saturday = burst(&mut conn, 100, 5, "2024-06-01T10");
    let sunday = burst(&mut conn, 200, 5, "2024-06-02T10");
    place(&mut conn, &saturday, 2);
    place(&mut conn, &sunday, 2);

    refresh(&mut conn, &temp.path().join("no-models"), &Settings::default())?;
    let found = trips::list(&conn, temp.path())?;
    assert_eq!(found.len(), 1);
    let trip = &found[0];
    assert_eq!((trip.place_name.as_deref(), trip.country_code.as_deref()), (Some("Annecy"), Some("FR")));
    assert_eq!((trip.event_count, trip.asset_count), (2, 10));
    assert!(trip.start_at.starts_with("2024-06-01") && trip.end_at.starts_with("2024-06-02"));
    let scope = AssetQuery::scope(AssetScope::Trip { trip_id: trip.id });
    assert_eq!(assets::count(&conn, &scope)?, 10);
    trips::rename(&conn, trip.id, Some("Annecy with friends"))?;
    assert_eq!(trips::list(&conn, temp.path())?[0].title.as_deref(), Some("Annecy with friends"));
    Ok(())
}
