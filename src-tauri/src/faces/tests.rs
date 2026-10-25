use super::*;
use crate::{
    assets::{self, tests::seed, Disposal},
    db,
    models::{AssetQuery, AssetScope},
    semantic::encoders::normalize,
};
use tempfile::{tempdir, TempDir};

/// Pseudo-random unit vector.
fn random(seed: u64) -> Vec<f32> {
    let mut state = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
    let mut vector: Vec<f32> = (0..EMBEDDING_DIM)
        .map(|_| {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((state >> 33) as f32 / (1u64 << 31) as f32) - 0.5
        })
        .collect();
    normalize(&mut vector);
    vector
}

/// A face of the person `base`, varied by `seed` (similarity to base ≈ 0.85).
fn face_of(base: &[f32], seed: u64) -> Vec<f32> {
    let noise = random(seed);
    let mut vector: Vec<f32> = base.iter().zip(&noise).map(|(b, n)| b + 0.6 * n).collect();
    normalize(&mut vector);
    vector
}

fn found(embedding: Vec<f32>) -> FoundFace {
    FoundFace {
        x: 0.4,
        y: 0.3,
        width: 0.1,
        height: 0.12,
        score: 0.95,
        embedding,
        crop: image::DynamicImage::new_rgb8(8, 8),
    }
}

struct Fixture {
    _temp: TempDir,
    root: PathBuf,
    conn: Connection,
}

fn fixture() -> Fixture {
    let temp = tempdir().unwrap();
    let root = temp.path().to_path_buf();
    let conn = db::create(&root).unwrap();
    Fixture { _temp: temp, root, conn }
}

/// A photo with the given faces; returns the photo id.
fn photo(fx: &mut Fixture, n: u64, faces: Vec<Vec<f32>>) -> i64 {
    let sha = format!("{n:04x}{}", "ab".repeat(30));
    let id = seed(&mut fx.conn, &sha, &format!("2024-01-{:02}T10:00:00+00:00", n % 28 + 1), "image");
    let faces: Vec<FoundFace> = faces.into_iter().map(found).collect();
    store_faces(&fx.conn, &fx.root, id, &sha, &faces).unwrap();
    id
}

fn person_of_photo(conn: &Connection, asset_id: i64) -> Option<i64> {
    conn.query_row("SELECT person_id FROM faces WHERE asset_id = ?1", [asset_id], |row| row.get(0)).unwrap()
}

#[test]
fn groups_faces_into_people_and_assigns_new_ones() -> Result<(), String> {
    let mut fx = fixture();
    let (emma, leo) = (random(1), random(2));
    let emma_photos: Vec<i64> = (0..4).map(|i| photo(&mut fx, 10 + i, vec![face_of(&emma, 100 + i)])).collect();
    let leo_photos: Vec<i64> = (0..3).map(|i| photo(&mut fx, 20 + i, vec![face_of(&leo, 200 + i)])).collect();
    let stranger = photo(&mut fx, 30, vec![random(3)]);

    let report = organize(&mut fx.conn)?;
    assert_eq!(report, OrganizeReport { assigned: 0, new_people: 2 });
    let emma_id = person_of_photo(&fx.conn, emma_photos[0]).unwrap();
    assert!(emma_photos.iter().all(|&p| person_of_photo(&fx.conn, p) == Some(emma_id)));
    let leo_id = person_of_photo(&fx.conn, leo_photos[0]).unwrap();
    assert_ne!(emma_id, leo_id);
    assert_eq!(person_of_photo(&fx.conn, stranger), None, "a single face is no person yet");

    // A new photo of Emma joins her.
    let new_photo = photo(&mut fx, 40, vec![face_of(&emma, 999)]);
    assert_eq!(organize(&mut fx.conn)?, OrganizeReport { assigned: 1, new_people: 0 });
    assert_eq!(person_of_photo(&fx.conn, new_photo), Some(emma_id));

    let people = list_people(&fx.conn, &fx.root)?;
    assert_eq!(people.iter().map(|p| p.asset_count).collect::<Vec<_>>(), vec![5, 3]);
    assert!(people[0].crop_path.as_deref().is_some_and(|path| Path::new(path).is_file()));
    Ok(())
}

#[test]
fn corrections_are_kept() -> Result<(), String> {
    let mut fx = fixture();
    let emma = random(1);
    let photos: Vec<i64> = (0..4).map(|i| photo(&mut fx, 10 + i, vec![face_of(&emma, 100 + i)])).collect();
    organize(&mut fx.conn)?;
    let person = person_of_photo(&fx.conn, photos[0]).unwrap();

    // "Not this person" is never undone by grouping.
    let face: i64 = fx
        .conn
        .query_row("SELECT id FROM faces WHERE asset_id = ?1", [photos[3]], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    remove_face_from_person(&mut fx.conn, face)?;
    organize(&mut fx.conn)?;
    assert_eq!(person_of_photo(&fx.conn, photos[3]), None);

    // Naming: the name is unique and the person's faces become confirmed.
    rename_person(&fx.conn, person, " Emma ")?;
    assert_eq!(find_by_name(&fx.conn, "emma", None)?, Some(person));
    assert_eq!(find_by_name(&fx.conn, "emma", Some(person))?, None);

    // Naming the removed face explicitly puts it back.
    assert_eq!(name_face(&mut fx.conn, face, "EMMA")?, person);
    assert_eq!(person_of_photo(&fx.conn, photos[3]), Some(person));
    Ok(())
}

#[test]
fn merging_people() -> Result<(), String> {
    let mut fx = fixture();
    let a = photo(&mut fx, 1, vec![random(1)]);
    let b = photo(&mut fx, 2, vec![random(2)]);
    let face = |asset: i64| -> i64 { fx.conn.query_row("SELECT id FROM faces WHERE asset_id = ?1", [asset], |r| r.get(0)).unwrap() };
    let (face_a, face_b) = (face(a), face(b));
    let emma = name_face(&mut fx.conn, face_a, "Emma")?;
    let emma_too = name_face(&mut fx.conn, face_b, "Emma B")?;
    merge_people(&mut fx.conn, &[emma_too], emma)?;
    assert_eq!(person_of_photo(&fx.conn, b), Some(emma));
    let people = list_people(&fx.conn, &fx.root)?;
    assert_eq!(people.len(), 1);
    assert_eq!((people[0].name.as_deref(), people[0].asset_count), (Some("Emma"), 2));
    Ok(())
}

#[test]
fn people_in_views_and_search() -> Result<(), String> {
    let mut fx = fixture();
    let with_emma = photo(&mut fx, 1, vec![random(1)]);
    let without = photo(&mut fx, 2, vec![random(2)]);
    let face: i64 = fx
        .conn
        .query_row("SELECT id FROM faces WHERE asset_id = ?1", [with_emma], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let emma = name_face(&mut fx.conn, face, "Emma Martin")?;

    let scope = AssetQuery::scope(AssetScope::Person { person_id: emma });
    assert_eq!(assets::list_ids(&fx.conn, &scope, 0, 10)?, vec![with_emma]);
    let search = |text: &str| AssetQuery { search: Some(text.into()), ..AssetQuery::scope(AssetScope::Library) };
    assert_eq!(assets::list_ids(&fx.conn, &search("emm"), 0, 10)?, vec![with_emma]);
    assert_eq!(assets::list_ids(&fx.conn, &search("mart"), 0, 10)?, vec![with_emma], "any word of the name");
    assert!(assets::list_ids(&fx.conn, &search("ma"), 0, 10)?.contains(&with_emma));
    assert_eq!(assets::count(&fx.conn, &search("mma"))?, 0, "names match from the start of a word");
    assert_eq!(assets::count(&fx.conn, &search("%"))?, 0);

    set_person_hidden(&fx.conn, emma, true)?;
    assert_eq!(assets::count(&fx.conn, &search("emma"))?, 0, "hidden people are not searchable");
    let _ = without;
    Ok(())
}

#[test]
fn face_data_can_be_deleted_and_never_leaves_in_snapshots() -> Result<(), String> {
    let mut fx = fixture();
    let a = photo(&mut fx, 1, vec![random(1)]);
    let face: i64 = fx
        .conn
        .query_row("SELECT id FROM faces WHERE asset_id = ?1", [a], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    name_face(&mut fx.conn, face, "Emma")?;
    assert!(fx.root.join(CROPS_DIR).is_dir());

    // A snapshot copy loses every face, person and name.
    let copy = fx.root.join("copy.sqlite");
    fx.conn
        .execute("VACUUM INTO ?1", [storage::path_string(&copy)])
        .map_err(|e| e.to_string())?;
    strip_from_copy(&copy)?;
    let bytes = fs::read(&copy).map_err(|e| e.to_string())?;
    assert!(!bytes.windows(4).any(|w| w == b"Emma"), "the name is gone, free pages included");
    let copy_conn = Connection::open(&copy).map_err(|e| e.to_string())?;
    let rows: i64 = copy_conn
        .query_row("SELECT (SELECT COUNT(*) FROM faces) + (SELECT COUNT(*) FROM people)", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    assert_eq!(rows, 0);

    delete_all(&fx.conn, &fx.root)?;
    assert!(list_people(&fx.conn, &fx.root)?.is_empty());
    assert!(!fx.root.join(CROPS_DIR).exists());
    Ok(())
}

#[test]
fn purging_a_photo_removes_its_faces() -> Result<(), String> {
    let mut fx = fixture();
    let a = photo(&mut fx, 1, vec![random(1), random(2)]);
    let crops = crop_keys(&fx.conn, a)?;
    assert_eq!(crops.len(), 2);
    assets::soft_delete(&mut fx.conn, &[a])?;
    assets::purge_deleted(&mut fx.conn, &fx.root, true, 30, Disposal::Delete)?;
    let faces: i64 = fx.conn.query_row("SELECT COUNT(*) FROM faces", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    assert_eq!(faces, 0);
    assert!(crops.iter().all(|key| !storage::resolve(&fx.root, key).exists()));
    Ok(())
}

#[test]
fn look_alike_chains_do_not_merge_groups() {
    // Faces turning from `a` to its opposite in small steps: each looks like
    // the next one, but the first and the last are clearly different.
    let a = random(1);
    let mut b = random(2);
    let along = dot(&a, &b);
    b.iter_mut().zip(&a).for_each(|(x, y)| *x -= along * y);
    normalize(&mut b);
    let chain: Vec<Vec<f32>> = (0..=8)
        .map(|step| {
            let angle = std::f32::consts::PI * step as f32 / 8.0;
            a.iter().zip(&b).map(|(x, y)| angle.cos() * x + angle.sin() * y).collect()
        })
        .collect();
    assert!(chain.windows(2).all(|pair| dot(&pair[0], &pair[1]) >= CLUSTER_SIMILARITY));
    let faces: Vec<(&[f32], i64)> = chain.iter().zip(0..).map(|(face, photo)| (face.as_slice(), photo)).collect();
    let groups = group_faces(&faces);
    assert!(groups.iter().all(|g| !(g.contains(&0) && g.contains(&8))), "{groups:?}");
}

#[test]
fn faces_of_one_photo_are_different_people() -> Result<(), String> {
    // Two faces of the same photo that look alike (e.g. a reflection or twins).
    let emma = random(1);
    let faces: Vec<Vec<f32>> = (0..6).map(|i| face_of(&emma, 100 + i)).collect();
    let input: Vec<(&[f32], i64)> = faces.iter().zip([1, 1, 2, 3, 4, 5]).map(|(face, photo)| (face.as_slice(), photo)).collect();
    let groups = group_faces(&input);
    assert!(groups.iter().all(|g| !(g.contains(&0) && g.contains(&1))), "{groups:?}");

    // Nor are they assigned to the same person later.
    let mut fx = fixture();
    let photos: Vec<i64> = (0..4).map(|i| photo(&mut fx, 10 + i, vec![face_of(&emma, 200 + i)])).collect();
    organize(&mut fx.conn)?;
    let person = person_of_photo(&fx.conn, photos[0]);
    let pair = photo(&mut fx, 20, vec![face_of(&emma, 300), face_of(&emma, 301)]);
    organize(&mut fx.conn)?;
    let mut stmt = fx.conn.prepare("SELECT person_id FROM faces WHERE asset_id = ?1").unwrap();
    let assigned: Vec<Option<i64>> = stmt.query_map([pair], |row| row.get(0)).unwrap().map(Result::unwrap).collect();
    assert_eq!(assigned.iter().filter(|&&p| p == person).count(), 1, "{assigned:?}");
    Ok(())
}
