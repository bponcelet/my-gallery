use super::*;
use crate::{
    assets::{self, Flag},
    db,
    import::{import_one, ImportContext, ImportOutcome},
    media,
    models::ImportCandidate,
};
use image::GenericImageView;
use tempfile::{tempdir, TempDir};

struct Fixture {
    temp: TempDir,
    root: PathBuf,
    conn: Connection,
    photos: Vec<i64>,
}

/// A library with three large photos taken on the same afternoon.
fn fixture() -> Fixture {
    let temp = tempdir().unwrap();
    let root = temp.path().join("library");
    let sources = temp.path().join("sources");
    fs::create_dir_all(&sources).unwrap();
    storage::ensure_layout(&root).unwrap();
    let mut conn = db::create(&root).unwrap();
    let mut photos = Vec::new();
    for (n, shade) in [40u8, 120, 200].iter().enumerate() {
        let path = sources.join(format!("IMG_{n}.png"));
        image::RgbImage::from_pixel(2400, 1600, image::Rgb([*shade, 0, 0])).save(&path).unwrap();
        let candidate = ImportCandidate {
            source_path: storage::path_string(&path),
            sha256: media::compute_sha256(&path).unwrap(),
            media_type: "image".into(),
            file_name: None,
        };
        match import_one(&mut conn, &root, &candidate, ImportContext::default()).unwrap() {
            ImportOutcome::Imported(id) | ImportOutcome::Duplicate(id) => photos.push(id),
        }
    }
    Fixture { temp, root, conn, photos }
}

#[test]
fn hidden_photos_are_never_shared() -> Result<(), String> {
    let mut fx = fixture();
    assets::set_flag(&mut fx.conn, &[fx.photos[1]], Flag::Hidden, true)?;
    assets::soft_delete(&mut fx.conn, &[fx.photos[2]])?;
    assert_eq!(shareable(&fx.conn, &fx.photos, None)?, vec![fx.photos[0]]);
    Ok(())
}

#[test]
fn messaging_copies_are_resized() -> Result<(), String> {
    let mut fx = fixture();
    let cache = fx.temp.path().join("share");
    let pack = prepare_for_messaging(&fx.conn, &fx.root, &fx.photos, &cache, |_, _| {})?;
    assert_eq!(pack.files.len(), 3);
    assert!(pack.failed.is_empty(), "{:?}", pack.failed);
    for file in &pack.files {
        assert!(file.ends_with(".jpg"), "{file}");
        let image = image::open(file).map_err(|e| e.to_string())?;
        assert_eq!(image.dimensions(), (MESSAGE_EDGE, MESSAGE_EDGE * 2 / 3));
    }
    let too_many: Vec<i64> = (0..=MAX_MESSAGE_ITEMS)
        .map(|n| crate::assets::tests::seed(&mut fx.conn, &format!("{n:04x}{}", "bb".repeat(30)), "2024-01-01T10:00:00+00:00", "image"))
        .collect();
    let err = prepare_for_messaging(&fx.conn, &fx.root, &too_many, &cache, |_, _| {}).unwrap_err();
    assert!(err.contains("100"), "{err}");
    Ok(())
}

#[test]
fn gallery_export_is_self_contained() -> Result<(), String> {
    let fx = fixture();
    let drive = fx.temp.path().join("usb");
    fs::create_dir_all(&drive).map_err(|e| e.to_string())?;
    let text = gallery::GalleryText {
        title: "Emma's birthday <3".into(),
        subtitle: "12 May 2026".into(),
        count: "3 photos".into(),
        language: "en".into(),
        ..Default::default()
    };
    let folder = gallery::export_gallery(&fx.conn, &fx.root, &fx.photos, &drive, &text, |_, _| {})?;
    assert!(folder.file_name().unwrap().to_string_lossy().ends_with("Emma's birthday _3"), "{}", folder.display());
    let html = fs::read_to_string(folder.join("index.html")).map_err(|e| e.to_string())?;
    assert!(html.contains("<h1>Emma&#39;s birthday &lt;3</h1>") || html.contains("<h1>Emma's birthday &lt;3</h1>"));
    assert!(html.contains("photos/IMG_0.png") && html.contains("thumbs/0001.jpg"));
    assert_eq!(fs::read_dir(folder.join("photos")).map_err(|e| e.to_string())?.count(), 3);
    let thumb = image::open(folder.join("thumbs/0001.jpg")).map_err(|e| e.to_string())?;
    assert_eq!(thumb.dimensions(), (640, 427));
    // Exporting again does not overwrite the first export.
    let again = gallery::export_gallery(&fx.conn, &fx.root, &fx.photos, &drive, &text, |_, _| {})?;
    assert_ne!(again, folder);
    Ok(())
}

/// Puts a face of a new person named `name` on `asset_id`; returns the person.
fn face(conn: &mut Connection, root: &Path, asset_id: i64, name: &str) -> i64 {
    let sha: String = conn.query_row("SELECT sha256 FROM assets WHERE id = ?1", [asset_id], |r| r.get(0)).unwrap();
    let found = crate::faces::FoundFace {
        x: 0.1, y: 0.1, width: 0.2, height: 0.2, score: 0.95,
        embedding: vec![1.0; 128], crop: image::DynamicImage::new_rgb8(4, 4),
    };
    crate::faces::store_faces(conn, root, asset_id, &sha, &[found]).unwrap();
    let face_id: i64 = conn.query_row("SELECT id FROM faces WHERE asset_id = ?1", [asset_id], |r| r.get(0)).unwrap();
    crate::faces::name_face(conn, face_id, name).unwrap()
}

#[test]
fn groups_get_suggestions_for_recent_events() -> Result<(), String> {
    let mut fx = fixture();
    // Make the photos a recent event (5 photos needed: add two more dates).
    let today = Local::now().format("%Y-%m-%d").to_string();
    for (n, id) in fx.photos.iter().enumerate() {
        fx.conn
            .execute("UPDATE assets SET captured_at = ?1 WHERE id = ?2", (format!("{today}T10:0{n}:00+00:00"), id))
            .map_err(|e| e.to_string())?;
    }
    for n in 3..5 {
        crate::assets::tests::seed(&mut fx.conn, &format!("{n:04x}{}", "aa".repeat(30)), &format!("{today}T10:0{n}:00+00:00"), "image");
    }
    let emma = face(&mut fx.conn, &fx.root, fx.photos[0], "Emma");
    face(&mut fx.conn, &fx.root, fx.photos[1], "Leo");
    crate::events::refresh(&mut fx.conn, &fx.root.join("no-models"), &Default::default())?;
    let cache = fx.temp.path().join("share");

    // No group, no suggestion.
    assert_eq!(suggest(&fx.conn, &fx.root, &cache)?, 0);
    let family = create_group(&fx.conn, "Family")?;
    set_members(&mut fx.conn, family, &[emma])?;
    assert_eq!(list_groups(&fx.conn)?[0].members.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), vec!["Emma"]);
    assert_eq!(suggest(&fx.conn, &fx.root, &cache)?, 1);
    let suggestions = list_suggestions(&fx.conn)?;
    assert_eq!((suggestions[0].status.as_str(), suggestions[0].asset_count), ("new", 1), "only photos with Emma");
    assert_eq!(shareable(&fx.conn, &fx.photos, Some(family))?, vec![fx.photos[0]]);

    // "Prepare" readies the files; nothing is sent.
    set_automation(&fx.conn, family, Automation::Prepare)?;
    suggest(&fx.conn, &fx.root, &cache)?;
    let prepared = &list_suggestions(&fx.conn)?[0];
    assert_eq!(prepared.status, "prepared");
    let pack = prepared_pack(prepared.prepared_folder.as_deref().unwrap())?.unwrap();
    assert_eq!(pack.files.len(), 1);

    // Dismissed suggestions are not offered again; "off" drops open ones.
    close_suggestion(&fx.conn, prepared.event_id, family, "dismissed")?;
    assert_eq!(suggest(&fx.conn, &fx.root, &cache)?, 0);
    assert!(list_suggestions(&fx.conn)?.is_empty());
    assert!(close_suggestion(&fx.conn, prepared.event_id, family, "sent").is_err());
    set_automation(&fx.conn, family, Automation::Off)?;
    delete_group(&fx.conn, family)?;
    assert!(list_groups(&fx.conn)?.is_empty());
    Ok(())
}
