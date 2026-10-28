use super::*;
use crate::{
    assets::{self, tests::seed},
    db,
};
use tempfile::{tempdir, TempDir};

struct Fixture {
    _temp: TempDir,
    root: std::path::PathBuf,
    conn: Connection,
}

fn fixture() -> Fixture {
    let temp = tempdir().unwrap();
    let root = temp.path().to_path_buf();
    let conn = db::create(&root).unwrap();
    Fixture { _temp: temp, root, conn }
}

/// A 32×32 picture: diagonal stripes of the given frequency.
fn picture(frequency: f32) -> Vec<u8> {
    (0..PIXELS)
        .map(|i| {
            let (x, y) = ((i % SIDE as usize) as f32, (i / SIDE as usize) as f32);
            (128.0 + 100.0 * ((x + y) * frequency).sin()) as u8
        })
        .collect()
}

/// The same picture after a lossy re-save: small noise.
fn resaved(pixels: &[u8], seed: usize) -> Vec<u8> {
    pixels.iter().enumerate().map(|(i, &p)| p.saturating_add(((i * 7 + seed) % 5) as u8)).collect()
}

fn item(fx: &mut Fixture, n: u64, pixels: &[u8]) -> i64 {
    let sha = format!("{n:04x}{}", "cd".repeat(30));
    let id = seed(&mut fx.conn, &sha, &format!("2024-03-{:02}T10:00:00+00:00", n % 28 + 1), "image");
    store_fingerprint(&fx.conn, id, pixels).unwrap();
    id
}

fn set_ids(fx: &Fixture) -> Vec<Vec<i64>> {
    list_sets(&fx.conn, &fx.root).unwrap().into_iter().map(|set| set.items.iter().map(|i| i.id).collect()).collect()
}

#[test]
fn finds_copies_but_not_other_pictures() -> Result<(), String> {
    let mut fx = fixture();
    let original = item(&mut fx, 1, &picture(0.3));
    let copy = item(&mut fx, 2, &resaved(&picture(0.3), 3));
    let other = item(&mut fx, 3, &picture(0.7));
    let flat = item(&mut fx, 4, &[90; PIXELS]);
    let flat_too = item(&mut fx, 5, &[91; PIXELS]);
    assert_eq!(find_pairs(&mut fx.conn)?, 1);
    // The larger copy is suggested first.
    fx.conn.execute("UPDATE assets SET width = 4000, height = 3000 WHERE id = ?1", [copy]).map_err(|e| e.to_string())?;
    fx.conn.execute("UPDATE assets SET width = 800, height = 600 WHERE id = ?1", [original]).map_err(|e| e.to_string())?;
    let sets = list_sets(&fx.conn, &fx.root)?;
    assert_eq!(sets.len(), 1);
    assert_eq!(sets[0].kind, "copies");
    assert_eq!(sets[0].items.iter().map(|i| i.id).collect::<Vec<_>>(), vec![copy, original]);
    assert!(![other, flat, flat_too].iter().any(|id| sets[0].items.iter().any(|i| i.id == *id)));
    Ok(())
}

#[test]
fn raw_files_and_videos_of_other_lengths_are_not_duplicates() -> Result<(), String> {
    let mut fx = fixture();
    let jpeg = item(&mut fx, 1, &picture(0.3));
    let raw = item(&mut fx, 2, &picture(0.3));
    fx.conn.execute("UPDATE assets SET format = 'cr2' WHERE id = ?1", [raw]).map_err(|e| e.to_string())?;
    let clip = item(&mut fx, 3, &picture(0.5));
    let longer = item(&mut fx, 4, &picture(0.5));
    fx.conn
        .execute("UPDATE assets SET media_type = 'video', duration = 10 WHERE id = ?1", [clip])
        .and_then(|_| fx.conn.execute("UPDATE assets SET media_type = 'video', duration = 25 WHERE id = ?1", [longer]))
        .map_err(|e| e.to_string())?;
    assert_eq!(find_pairs(&mut fx.conn)?, 0, "{jpeg} {raw} {clip} {longer}");
    fx.conn.execute("UPDATE assets SET duration = 10.4 WHERE id = ?1", [longer]).map_err(|e| e.to_string())?;
    assert_eq!(find_pairs(&mut fx.conn)?, 1);
    Ok(())
}

fn shot(name: &str, at: &str, camera: Option<&str>) -> DuplicateItem {
    DuplicateItem {
        id: 0,
        file_name: name.into(),
        media_type: "image".into(),
        format: name.rsplit_once('.').map(|(_, ext)| ext.to_lowercase()),
        width: Some(4032),
        height: Some(3024),
        file_size: Some(1),
        duration: None,
        captured_at: Some(at.into()),
        favorite: false,
        thumb_path: None,
        thumb_version: 0,
        camera_model: camera.map(str::to_string),
        has_location: false,
    }
}

#[test]
fn bursts_are_shots_and_everything_else_copies() {
    let iphone = Some("iPhone 12");
    let at = "2023-08-14T20:25:19+02:00";
    // A burst, even within one second; or numbered close by without camera details.
    assert!(separate_shots(&shot("IMG_2540.JPG", at, iphone), &shot("IMG_2549.JPG", at, iphone)));
    assert!(separate_shots(&shot("IMG_2540.JPG", at, None), &shot("IMG_2542.JPG", "2023-08-14T20:31:00+02:00", None)));
    assert!(separate_shots(
        &shot("PXL_20240322_140639464.jpg", at, Some("Pixel 8")),
        &shot("PXL_20240322_140702118.jpg", "2023-08-14T20:25:42+02:00", Some("Pixel 8"))
    ));
    // Copies: another format, a renamed or re-exported file, another day.
    assert!(!separate_shots(&shot("IMG_2336.HEIC", at, iphone), &shot("IMG_2336.JPG", at, iphone)));
    assert!(!separate_shots(&shot("IMG_9844.JPG", at, iphone), &shot("IMG_9844.jpg", at, iphone)));
    assert!(!separate_shots(&shot("IMG_0102.JPG", at, iphone), &shot("IMG_0102 copy.JPG", at, iphone)));
    assert!(!separate_shots(&shot("IMG_1827.JPG", at, iphone), &shot("IMG_0236.JPG", "2024-01-01T10:00:00+01:00", iphone)));
    let mut small = shot("IMG_2541.JPG", at, iphone);
    small.width = Some(1024);
    assert!(!separate_shots(&shot("IMG_2540.JPG", at, iphone), &small));
}

#[test]
fn separate_shots_of_one_camera() -> Result<(), String> {
    let mut fx = fixture();
    let first = item(&mut fx, 1, &picture(0.3));
    let second = item(&mut fx, 2, &resaved(&picture(0.3), 1));
    fx.conn
        .execute(
            "UPDATE assets SET camera_model = 'iPhone 12', width = 4032, height = 3024, captured_at = '2024-03-02T10:00:00+00:00'",
            [],
        )
        .map_err(|e| e.to_string())?;
    find_pairs(&mut fx.conn)?;
    let sets = list_sets(&fx.conn, &fx.root)?;
    assert_eq!(sets[0].kind, "shots", "{first} {second}");
    Ok(())
}

#[test]
fn merging_keeps_one_with_what_the_others_had() -> Result<(), String> {
    let mut fx = fixture();
    let keep = item(&mut fx, 1, &picture(0.3));
    let other = item(&mut fx, 2, &resaved(&picture(0.3), 2));
    let album: i64 = {
        fx.conn.execute("INSERT INTO albums (name) VALUES ('Holidays')", []).map_err(|e| e.to_string())?;
        fx.conn.last_insert_rowid()
    };
    fx.conn
        .execute("INSERT INTO album_assets (album_id, asset_id) VALUES (?1, ?2)", (album, other))
        .and_then(|_| fx.conn.execute("UPDATE assets SET favorite = 1, caption = 'Lake', latitude = 45.9, longitude = 6.1 WHERE id = ?1", [other]))
        .map_err(|e| e.to_string())?;
    find_pairs(&mut fx.conn)?;

    merge(&mut fx.conn, &[DuplicateMerge { keep, others: vec![other] }])?;
    let kept = assets::get(&fx.conn, &fx.root, keep)?.unwrap();
    assert!(kept.favorite);
    assert_eq!(kept.caption.as_deref(), Some("Lake"));
    let (latitude, in_album): (Option<f64>, bool) = fx
        .conn
        .query_row(
            "SELECT latitude, EXISTS (SELECT 1 FROM album_assets WHERE album_id = ?2 AND asset_id = ?1) FROM assets WHERE id = ?1",
            (keep, album),
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|e| e.to_string())?;
    assert_eq!(latitude, Some(45.9));
    assert!(in_album);
    let deleted: Option<String> = fx
        .conn
        .query_row("SELECT deleted_at FROM assets WHERE id = ?1", [other], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    assert!(deleted.is_some(), "the other one is in Recently Deleted");
    assert!(set_ids(&fx).is_empty());

    // Restored, it is a duplicate again; until the user says it is not.
    assets::restore(&mut fx.conn, &[other])?;
    assert_eq!(set_ids(&fx).len(), 1);
    dismiss(&mut fx.conn, &[keep, other])?;
    find_pairs(&mut fx.conn)?;
    assert!(set_ids(&fx).is_empty());
    Ok(())
}

#[test]
fn purging_removes_fingerprints_and_pairs() -> Result<(), String> {
    let mut fx = fixture();
    let a = item(&mut fx, 1, &picture(0.3));
    let b = item(&mut fx, 2, &resaved(&picture(0.3), 4));
    find_pairs(&mut fx.conn)?;
    assets::soft_delete(&mut fx.conn, &[b])?;
    assets::purge_deleted(&mut fx.conn, &fx.root, true, 30, assets::Disposal::Delete)?;
    let left: i64 = fx
        .conn
        .query_row(
            "SELECT (SELECT COUNT(*) FROM asset_fingerprints) + (SELECT COUNT(*) FROM duplicate_pairs)",
            [],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    assert_eq!(left, 1, "only the fingerprint of {a} is left");
    Ok(())
}
