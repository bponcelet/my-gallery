use super::*;
use crate::{
    albums,
    import::{import_one, ImportContext, ImportOutcome},
    media,
    models::ImportCandidate,
    sync::{self, reconcile, SyncOptions},
};
use tempfile::{tempdir, TempDir};

struct Library {
    root: PathBuf,
    conn: Connection,
}

struct Fixture {
    temp: TempDir,
    folder: PathBuf,
    alice: Library,
    bob: Library,
}

fn library(temp: &Path, name: &str) -> Library {
    let root = temp.join(name);
    storage::ensure_layout(&root).unwrap();
    let conn = db::create(&root).unwrap();
    db::ensure_library_row(&conn, &root).unwrap();
    Library { root, conn }
}

fn fixture() -> Fixture {
    let temp = tempdir().unwrap();
    let folder = temp.path().join("nas");
    fs::create_dir_all(temp.path().join("sources")).unwrap();
    fs::create_dir_all(&folder).unwrap();
    let alice = library(temp.path(), "alice");
    let bob = library(temp.path(), "bob");
    Fixture { temp, folder, alice, bob }
}

/// Imports a picture; the same name and shade give the same file.
fn import(fx: &mut Fixture, bob: bool, name: &str, shade: u8) -> i64 {
    let path = fx.temp.path().join("sources").join(name);
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(64, 48, image::Rgb([shade, 90, 30])))
        .save(&path)
        .unwrap();
    let candidate = ImportCandidate {
        source_path: storage::path_string(&path),
        sha256: media::compute_sha256(&path).unwrap(),
        media_type: "image".into(),
        file_name: None,
    };
    let lib = if bob { &mut fx.bob } else { &mut fx.alice };
    match import_one(&mut lib.conn, &lib.root, &candidate, ImportContext::default()).unwrap() {
        ImportOutcome::Imported(id) | ImportOutcome::Duplicate(id) => id,
    }
}

fn sync(lib: &Library) -> SyncReport {
    let report = reconcile(&lib.conn, &lib.root, &SyncOptions::default(), |_| {}).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    report
}

fn sha(lib: &Library, id: i64) -> String {
    lib.conn.query_row("SELECT sha256 FROM assets WHERE id = ?1", [id], |row| row.get(0)).unwrap()
}

fn find(lib: &Library, sha256: &str) -> i64 {
    assets::find_by_sha(&lib.conn, sha256).unwrap().expect("item received")
}

fn summary(lib: &Library, id: i64) -> crate::models::AssetSummary {
    assets::get(&lib.conn, &lib.root, id).unwrap().unwrap()
}

fn album_names(lib: &Library, id: i64) -> Vec<String> {
    let mut stmt = lib
        .conn
        .prepare("SELECT al.name FROM album_assets aa JOIN albums al ON al.id = aa.album_id WHERE aa.asset_id = ?1")
        .unwrap();
    stmt.query_map([id], |row| row.get(0)).unwrap().map(Result::unwrap).collect()
}

/// Alice shares two photos (one with a title, keyword, place and album);
/// Bob has one of them too, and another one.
fn shared_family(fx: &mut Fixture) -> (String, String, String) {
    let lake = import(fx, false, "lake.png", 10);
    let both = import(fx, false, "both.png", 60);
    let conn = &mut fx.alice.conn;
    assets::update_info(conn, lake, Some("Lake".into()), None).unwrap();
    assets::update_keywords(conn, &[lake], &["summer".into()], true).unwrap();
    places::set_location(conn, lake, Some((45.9, 6.1))).unwrap();
    let album = albums::create(conn, "Holidays").unwrap();
    albums::add_assets(conn, album.id, &[lake]).unwrap();

    let status = join(&fx.alice.conn, &fx.alice.root, &fx.folder, "Alice", "Doe").unwrap();
    assert_eq!((status.joined, status.name.as_deref()), (true, Some("Doe")));
    assert_eq!(sync(&fx.alice).shared, 2);

    let bobs = import(fx, true, "bob.png", 200);
    import(fx, true, "both.png", 60);
    let status = join(&fx.bob.conn, &fx.bob.root, &fx.folder, "Bob", "Ignored").unwrap();
    assert_eq!(status.name.as_deref(), Some("Doe"), "Bob joins the family in the folder");
    let report = sync(&fx.bob);
    assert_eq!((report.shared, report.received), (2, 1), "the photo both had is not received");
    (sha(&fx.alice, lake), sha(&fx.alice, both), sha(&fx.bob, bobs))
}

#[test]
fn members_receive_photos_with_their_details() {
    let mut fx = fixture();
    let (lake, _, _) = shared_family(&mut fx);
    let id = find(&fx.bob, &lake);
    let item = summary(&fx.bob, id);
    assert_eq!(item.title.as_deref(), Some("Lake"));
    assert_eq!(item.keywords, vec!["summer"]);
    assert_eq!(item.latitude, Some(45.9));
    assert_eq!(item.added_by.as_deref(), Some("Alice"));
    assert!(item.offloaded, "the original stays in the family folder");
    assert!(item.thumb_path.as_deref().is_some_and(|path| Path::new(path).is_file()));
    assert_eq!(album_names(&fx.bob, id), vec!["Holidays"]);

    // The viewer fetches the original from the family folder.
    let display = sync::local_display(&fx.bob.conn, &fx.bob.root, id).unwrap();
    assert!(display.is_file());
    assert!(display.starts_with(fx.bob.root.join(sync::CACHE_DIR)));

    let status = status(&fx.bob.conn).unwrap();
    let members: Vec<(&str, bool, i64)> = status.members.iter().map(|m| (m.name.as_str(), m.is_me, m.items)).collect();
    assert_eq!(members, vec![("Bob", true, 2), ("Alice", false, 1)]);
    assert_eq!(status.waiting, 0);
}

#[test]
fn edits_and_deletions_reach_everyone() {
    let mut fx = fixture();
    let (lake, both, bobs) = shared_family(&mut fx);
    let bob_lake = find(&fx.bob, &lake);
    assets::update_info(&fx.bob.conn, bob_lake, Some("Lake".into()), Some("Morning".into())).unwrap();
    let bob_both = find(&fx.bob, &both);
    assets::soft_delete(&mut fx.bob.conn, &[bob_both]).unwrap();
    let album: i64 = fx.bob.conn.query_row("SELECT id FROM albums", [], |row| row.get(0)).unwrap();
    albums::rename(&fx.bob.conn, album, "Summer 2024").unwrap();
    sync(&fx.bob);

    let report = sync(&fx.alice);
    assert_eq!(report.received, 1, "Bob's own photo");
    let alice_lake = find(&fx.alice, &lake);
    assert_eq!(summary(&fx.alice, alice_lake).caption.as_deref(), Some("Morning"));
    assert!(summary(&fx.alice, find(&fx.alice, &both)).deleted_at.is_some());
    assert_eq!(album_names(&fx.alice, alice_lake), vec!["Summer 2024"]);
    assert_eq!(summary(&fx.alice, find(&fx.alice, &bobs)).added_by.as_deref(), Some("Bob"));

    // The last edit wins, whoever syncs first.
    assets::update_info(&fx.alice.conn, alice_lake, Some("Lac".into()), Some("Morning".into())).unwrap();
    sync(&fx.alice);
    assets::update_info(&fx.bob.conn, bob_lake, Some("Lake at dawn".into()), Some("Morning".into())).unwrap();
    sync(&fx.bob);
    sync(&fx.alice);
    assert_eq!(summary(&fx.alice, alice_lake).title.as_deref(), Some("Lake at dawn"));
    assert_eq!(summary(&fx.bob, bob_lake).title.as_deref(), Some("Lake at dawn"));

    // Restoring brings it back for everyone; nothing is published twice.
    let alice_both = find(&fx.alice, &both);
    assets::restore(&mut fx.alice.conn, &[alice_both]).unwrap();
    sync(&fx.alice);
    sync(&fx.bob);
    assert!(summary(&fx.bob, find(&fx.bob, &both)).deleted_at.is_none());
    let files = |member: &str| change_files(&member_dir(&fx.folder, member).join(CHANGES_DIR)).len();
    let me = member(&fx.bob.conn).unwrap().unwrap();
    let before = files(&me);
    sync(&fx.bob);
    sync(&fx.alice);
    sync(&fx.bob);
    assert_eq!(files(&me), before, "no echo of received changes");
}

fn add_face(lib: &Library, asset_id: i64, x: f64, name: Option<&str>) -> i64 {
    lib.conn
        .execute("INSERT INTO people (name, created_at) VALUES (?1, '2024-01-01')", [name])
        .unwrap();
    let person = lib.conn.last_insert_rowid();
    lib.conn
        .execute(
            "INSERT INTO faces (asset_id, x, y, width, height, score, embedding, person_id, created_at)
             VALUES (?1, ?2, 0.1, 0.2, 0.25, 0.99, x'00', ?3, '2024-01-01')",
            (asset_id, x, person),
        )
        .unwrap();
    person
}

fn person_name(lib: &Library, person: i64) -> Option<String> {
    lib.conn.query_row("SELECT name FROM people WHERE id = ?1", [person], |row| row.get(0)).unwrap()
}

#[test]
fn face_names_travel_but_local_names_win() {
    let mut fx = fixture();
    let (lake, both, _) = shared_family(&mut fx);
    add_face(&fx.alice, find(&fx.alice, &lake), 0.10, Some("Emma"));
    add_face(&fx.alice, find(&fx.alice, &both), 0.10, Some("Leo"));
    let unnamed = add_face(&fx.bob, find(&fx.bob, &lake), 0.11, None);
    let named = add_face(&fx.bob, find(&fx.bob, &both), 0.10, Some("Léon"));
    sync(&fx.alice);
    sync(&fx.bob);
    assert_eq!(person_name(&fx.bob, unnamed).as_deref(), Some("Emma"));
    assert_eq!(person_name(&fx.bob, named).as_deref(), Some("Léon"), "Bob's own name is kept");
}

#[test]
fn leaving_removes_the_family_items_only() {
    let mut fx = fixture();
    let (lake, both, bobs) = shared_family(&mut fx);
    assert_eq!(leave(&mut fx.bob.conn, &fx.bob.root).unwrap(), 1);
    assert!(assets::find_by_sha(&fx.bob.conn, &lake).unwrap().is_none());
    for kept in [&both, &bobs] {
        let owner: Option<String> = fx
            .bob
            .conn
            .query_row("SELECT owner FROM assets WHERE sha256 = ?1", [kept], |row| row.get(0))
            .unwrap();
        assert_eq!(owner, None);
    }
    assert!(!status(&fx.bob.conn).unwrap().joined);
    let target = &targets::list(&fx.bob.conn).unwrap()[0];
    assert_eq!(target.kind, targets::KIND_FOLDER, "still a backup location");
    assert!(sync(&fx.bob).errors.is_empty());
}

#[test]
fn deleted_items_leave_the_family_folder_after_the_bin() {
    let mut fx = fixture();
    let (_, both, _) = shared_family(&mut fx);
    let original: String = fx
        .alice
        .conn
        .query_row("SELECT value FROM family_state WHERE item = ?1 AND field = ?2", (&both, OBJECT), |row| row.get(0))
        .unwrap();
    let file = storage::resolve(&fx.folder, &original);
    assert!(file.is_file());
    let alice_both = find(&fx.alice, &both);
    assets::soft_delete(&mut fx.alice.conn, &[alice_both]).unwrap();
    sync(&fx.alice);
    let target = targets::list(&fx.alice.conn).unwrap().remove(0);
    let me = member(&fx.alice.conn).unwrap().unwrap();
    let later = stamp_at(Utc::now() + Duration::days(BIN_DAYS + 1), "");
    assert_eq!(clean_bin(&fx.alice.conn, &target, &me, &later).unwrap(), 0, "still in Recently Deleted");

    assets::purge_deleted(&mut fx.alice.conn, &fx.alice.root, true, 30, assets::Disposal::Delete).unwrap();
    let bin_start = stamp_at(Utc::now() - Duration::days(BIN_DAYS), "");
    assert_eq!(clean_bin(&fx.alice.conn, &target, &me, &bin_start).unwrap(), 0, "kept during the bin period");
    assert_eq!(clean_bin(&fx.alice.conn, &target, &me, &later).unwrap(), 1);
    assert!(!file.exists());
    assert_eq!(clean_bin(&fx.alice.conn, &target, &me, &later).unwrap(), 0);
    // Bob only deletes what he deleted himself.
    let bob_target = targets::list(&fx.bob.conn).unwrap().remove(0);
    let bob = member(&fx.bob.conn).unwrap().unwrap();
    assert_eq!(clean_bin(&fx.bob.conn, &bob_target, &bob, &later).unwrap(), 0);
}

#[test]
fn hidden_items_are_not_shared() {
    let mut fx = fixture();
    let secret = import(&mut fx, false, "secret.png", 120);
    assets::set_flag(&mut fx.alice.conn, &[secret], assets::Flag::Hidden, true).unwrap();
    join(&fx.alice.conn, &fx.alice.root, &fx.folder, "Alice", "Doe").unwrap();
    assert_eq!(sync(&fx.alice).shared, 0);
    join(&fx.bob.conn, &fx.bob.root, &fx.folder, "Bob", "").unwrap();
    assert_eq!(sync(&fx.bob).received, 0);
}
