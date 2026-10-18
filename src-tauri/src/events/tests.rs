use super::*;
use crate::{
    assets::{self, tests::seed, Disposal},
    db,
    models::{AssetQuery, AssetScope},
};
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
