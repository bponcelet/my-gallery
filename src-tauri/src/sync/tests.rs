use super::*;
use crate::{
    assets,
    import::{import_one, ImportContext, ImportOutcome},
    models::ImportCandidate,
};
use tempfile::{tempdir, TempDir};

struct Fixture {
    _temp: TempDir,
    root: PathBuf,
    nas: PathBuf,
    conn: Connection,
    photos: Vec<i64>,
}

fn import_png(conn: &mut Connection, root: &Path, dir: &Path, name: &str, shade: u8) -> i64 {
    let path = dir.join(name);
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(64, 48, image::Rgb([shade, 10, 10])))
        .save(&path)
        .unwrap();
    let candidate = ImportCandidate {
        source_path: storage::path_string(&path),
        sha256: media::compute_sha256(&path).unwrap(),
        media_type: "image".into(),
        file_name: None,
    };
    match import_one(conn, root, &candidate, ImportContext::default()).unwrap() {
        ImportOutcome::Imported(id) | ImportOutcome::Duplicate(id) => id,
    }
}

fn fixture() -> Fixture {
    let temp = tempdir().unwrap();
    let root = temp.path().join("library");
    let nas = temp.path().join("nas");
    let sources = temp.path().join("sources");
    for dir in [&nas, &sources] {
        fs::create_dir_all(dir).unwrap();
    }
    storage::ensure_layout(&root).unwrap();
    let mut conn = db::create(&root).unwrap();
    db::ensure_library_row(&conn, &root).unwrap();
    let photos = vec![
        import_png(&mut conn, &root, &sources, "a.png", 10),
        import_png(&mut conn, &root, &sources, "b.png", 200),
    ];
    Fixture { _temp: temp, root, nas, conn, photos }
}

fn original_path(fx: &Fixture, id: i64) -> PathBuf {
    let key: String = fx
        .conn
        .query_row("SELECT original_key FROM assets WHERE id = ?1", [id], |r| r.get(0))
        .unwrap();
    storage::resolve(&fx.root, &key)
}

fn run(fx: &Fixture) -> SyncReport {
    reconcile(&fx.conn, &fx.root, &SyncOptions::default(), |_| {}).unwrap()
}

#[test]
fn backup_offload_fetch_and_recall() -> Result<(), String> {
    let mut fx = fixture();
    let target = targets::add(&fx.conn, &fx.root, "NAS", &fx.nas)?;
    assert!(fx.nas.join(targets::MARKER_FILE).is_file());

    let report = run(&fx);
    assert_eq!(report.copied, 2);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let status = &targets::statuses(&fx.conn)?[0];
    assert_eq!((status.online, status.verified, status.total), (true, 2, 2));
    assert!(status.last_sync_at.is_some());
    let snapshots = fx.nas.join(SNAPSHOTS_DIR).join(db::library_uuid(&fx.conn)?);
    assert_eq!(fs::read_dir(&snapshots).map_err(|e| e.to_string())?.count(), 1);
    assert_eq!(run(&fx).copied, 0, "second run has nothing to copy");

    // Offload: local original removed, preview kept, original fetched on demand.
    let [a, b] = [fx.photos[0], fx.photos[1]];
    let local_a = original_path(&fx, a);
    set_offload(&mut fx.conn, &[a], true)?;
    assert_eq!(run(&fx).offloaded, 1);
    assert!(!local_a.exists());
    let asset = assets::get(&fx.conn, &fx.root, a)?.unwrap();
    assert!(asset.offloaded);
    assert_ne!(asset.display_path, asset.original_path, "displayed from the local preview");
    assert!(Path::new(&asset.display_path).is_file());
    assert_eq!(asset.copies.len(), 1);
    let sha: String = fx.conn.query_row("SELECT sha256 FROM assets WHERE id = ?1", [a], |r| r.get(0)).map_err(|e| e.to_string())?;
    let fetched = local_original(&fx.conn, &fx.root, a)?;
    assert!(fetched.starts_with(fx.root.join(CACHE_DIR)));
    assert_eq!(media::compute_sha256(&fetched)?, sha);
    assert_eq!(local_original(&fx.conn, &fx.root, b)?, original_path(&fx, b));
    assert_eq!(
        summary(&fx.conn)?,
        StorageSummary {
            assets: 2,
            backed_up: 2,
            offloaded: 1,
            offload_pending: 0,
            recall_pending: 0,
            local_bytes: fs::metadata(original_path(&fx, b)).map_err(|e| e.to_string())?.len() as i64,
        }
    );

    // A location holding the only copy of an offloaded original cannot be removed.
    assert!(targets::remove(&mut fx.conn, target.id).is_err());

    // Keep on this computer: downloaded back and verified.
    set_offload(&mut fx.conn, &[a], false)?;
    assert_eq!(run(&fx).recalled, 1);
    assert_eq!(media::compute_sha256(&local_a)?, sha);
    assert!(!assets::get(&fx.conn, &fx.root, a)?.unwrap().offloaded);
    targets::remove(&mut fx.conn, target.id)?;
    assert!(targets::statuses(&fx.conn)?.is_empty());
    Ok(())
}

#[test]
fn offline_target_never_loses_originals() -> Result<(), String> {
    let mut fx = fixture();
    targets::add(&fx.conn, &fx.root, "NAS", &fx.nas)?;
    let a = fx.photos[0];
    run(&fx);

    // NAS unplugged: nothing is offloaded, the status explains why.
    let unplugged = fx.nas.with_file_name("nas-unplugged");
    fs::rename(&fx.nas, &unplugged).map_err(|e| e.to_string())?;
    set_offload(&mut fx.conn, &[a], true)?;
    let report = run(&fx);
    assert_eq!(report.offloaded, 0);
    assert!(original_path(&fx, a).exists());
    let status = &targets::statuses(&fx.conn)?[0];
    assert!(!status.online);
    assert!(status.last_error.as_deref().unwrap_or("").starts_with("Offline"));
    assert_eq!(summary(&fx.conn)?.offload_pending, 1);

    // Back online: the pending offload completes; then offline again, the
    // original cannot be fetched and the error names the location.
    fs::rename(&unplugged, &fx.nas).map_err(|e| e.to_string())?;
    assert_eq!(run(&fx).offloaded, 1);
    fs::rename(&fx.nas, &unplugged).map_err(|e| e.to_string())?;
    let error = local_original(&fx.conn, &fx.root, a).unwrap_err();
    assert!(error.contains("NAS"), "{error}");

    // A different folder at the same path is not mistaken for the target.
    fs::create_dir_all(&fx.nas).map_err(|e| e.to_string())?;
    assert!(!targets::statuses(&fx.conn)?[0].online);
    Ok(())
}

#[test]
fn readding_a_target_adopts_and_verifies_existing_copies() -> Result<(), String> {
    let fx = fixture();
    targets::add(&fx.conn, &fx.root, "NAS", &fx.nas)?;
    assert_eq!(run(&fx).copied, 2);
    assert!(targets::add(&fx.conn, &fx.root, "Again", &fx.nas).is_err(), "same folder twice");

    // A second library (e.g. after a reinstall) pointing at the same share.
    let other_root = fx.root.with_file_name("library-2");
    storage::ensure_layout(&other_root)?;
    let mut other = db::create(&other_root)?;
    db::ensure_library_row(&other, &other_root)?;
    let sources = fx.root.with_file_name("sources");
    import_png(&mut other, &other_root, &sources, "a.png", 10);
    let b = import_png(&mut other, &other_root, &sources, "b.png", 200);

    // Corrupt b's copy on the NAS (same size, different bytes).
    let b_sha: String = other.query_row("SELECT sha256 FROM assets WHERE id = ?1", [b], |r| r.get(0)).map_err(|e| e.to_string())?;
    let b_key: String = other.query_row("SELECT original_key FROM assets WHERE id = ?1", [b], |r| r.get(0)).map_err(|e| e.to_string())?;
    let remote_b = storage::resolve(&fx.nas, &targets::object_key(&b_sha, &b_key)?);
    let mut bytes = fs::read(&remote_b).map_err(|e| e.to_string())?;
    let last = bytes.len() - 1;
    bytes[last] ^= 0xFF;
    fs::write(&remote_b, bytes).map_err(|e| e.to_string())?;

    targets::add(&other, &other_root, "NAS", &fx.nas)?;
    let report = reconcile(&other, &other_root, &SyncOptions::default(), |_| {})?;
    assert_eq!(report.verified, 1, "a's existing copy is adopted");
    assert_eq!(report.copied, 1, "b's corrupted copy is replaced");
    assert_eq!(media::compute_sha256(&remote_b)?, b_sha);
    Ok(())
}

#[test]
fn purge_moves_nothing_on_targets() -> Result<(), String> {
    let mut fx = fixture();
    targets::add(&fx.conn, &fx.root, "NAS", &fx.nas)?;
    run(&fx);
    let a = fx.photos[0];
    let sha: String = fx.conn.query_row("SELECT sha256 FROM assets WHERE id = ?1", [a], |r| r.get(0)).map_err(|e| e.to_string())?;
    let key: String = fx.conn.query_row("SELECT original_key FROM assets WHERE id = ?1", [a], |r| r.get(0)).map_err(|e| e.to_string())?;
    assets::soft_delete(&mut fx.conn, &[a])?;
    assets::purge_deleted(&mut fx.conn, &fx.root, true, 30, assets::Disposal::Delete)?;
    // The backup keeps the copy; the library forgets it.
    assert!(storage::resolve(&fx.nas, &targets::object_key(&sha, &key)?).is_file());
    assert_eq!(targets::statuses(&fx.conn)?[0].verified, 1);
    Ok(())
}

#[test]
fn space_limit_offloads_the_oldest_originals_first() -> Result<(), String> {
    let fx = fixture();
    let [a, b] = [fx.photos[0], fx.photos[1]];
    fx.conn
        .execute("UPDATE assets SET captured_at = CASE id WHEN ?1 THEN '2024-05-01T10:00:00+02:00' ELSE '2010-05-01T10:00:00+02:00' END", [a])
        .map_err(|e| e.to_string())?;
    let size_a = fs::metadata(original_path(&fx, a)).map_err(|e| e.to_string())?.len();
    let options = SyncOptions { local_limit_bytes: Some(size_a) };
    // Nothing is offloaded without a copy elsewhere.
    assert_eq!(reconcile(&fx.conn, &fx.root, &options, |_| {})?.offloaded, 0);

    targets::add(&fx.conn, &fx.root, "NAS", &fx.nas)?;
    let report = reconcile(&fx.conn, &fx.root, &options, |_| {})?;
    assert_eq!(report.offloaded, 1);
    assert!(!original_path(&fx, b).exists(), "the older photo leaves this computer");
    assert!(original_path(&fx, a).exists());
    assert_eq!(reconcile(&fx.conn, &fx.root, &options, |_| {})?.offloaded, 0);
    Ok(())
}

#[test]
fn offloaded_originals_are_backed_up_from_another_location() -> Result<(), String> {
    let mut fx = fixture();
    targets::add(&fx.conn, &fx.root, "NAS", &fx.nas)?;
    run(&fx);
    set_offload(&mut fx.conn, &fx.photos, true)?;
    assert_eq!(run(&fx).offloaded, 2);

    let drive = fx.nas.with_file_name("drive");
    fs::create_dir_all(&drive).map_err(|e| e.to_string())?;
    targets::add(&fx.conn, &fx.root, "Drive", &drive)?;
    assert_eq!(run(&fx).copied, 2, "copied from the NAS");
    assert!(targets::statuses(&fx.conn)?.iter().all(|t| t.verified == 2));
    Ok(())
}

#[test]
fn cache_keeps_the_most_recently_used_originals() -> Result<(), String> {
    let mut fx = fixture();
    targets::add(&fx.conn, &fx.root, "NAS", &fx.nas)?;
    run(&fx);
    set_offload(&mut fx.conn, &fx.photos, true)?;
    run(&fx);
    let first = local_original(&fx.conn, &fx.root, fx.photos[0])?;
    std::thread::sleep(Duration::from_millis(20));
    let second = local_original(&fx.conn, &fx.root, fx.photos[1])?;
    let limit = fs::metadata(&second).map_err(|e| e.to_string())?.len();
    assert_eq!(trim_cache(&fx.root, limit)?, 1);
    assert!(!first.exists() && second.exists());
    Ok(())
}
