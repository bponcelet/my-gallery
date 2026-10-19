use super::*;
use crate::{
    models::{AssetQuery, AssetScope},
    storage,
};
use tempfile::{tempdir, TempDir};

struct Fixture {
    _temp: TempDir,
    root: PathBuf,
    conn: Connection,
    photos: PathBuf,
}

/// A library, and a Photos library (files only) with `count` photos.
fn fixture(count: u8) -> Fixture {
    let temp = tempdir().unwrap();
    let root = temp.path().join("library");
    storage::ensure_layout(&root).unwrap();
    let conn = db::create(&root).unwrap();
    let photos = temp.path().join("Family.photoslibrary");
    for n in 0..count {
        let path = photos.join(format!("Masters/2024/05/0{n}/IMG_{n}.png"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        image::RgbImage::from_pixel(16, 12, image::Rgb([n * 40, 0, 0])).save(&path).unwrap();
    }
    Fixture { _temp: temp, root, conn, photos }
}

const OPTIONS: PhotosImportOptions = PhotosImportOptions { include_hidden: true, albums: true };

fn library_count(conn: &Connection) -> i64 {
    crate::assets::count(conn, &AssetQuery::scope(AssetScope::Library)).unwrap()
}

#[test]
fn imports_in_the_background_and_reports_progress() -> Result<(), String> {
    let mut fx = fixture(3);
    let id = create_photos_import(&fx.conn, &fx.photos, OPTIONS)?;
    assert!(create_photos_import(&fx.conn, &fx.photos, OPTIONS).is_err(), "one job per source at a time");
    assert_eq!(next_job(&fx.conn)?, Some(id));

    let mut updates = Vec::new();
    run(&mut fx.conn, &fx.root, id, true, |job| updates.push((job.status.clone(), job.phase.clone(), job.done)))?;
    assert_eq!(updates.first(), Some(&("running".to_string(), Some("reading".to_string()), 0)));
    assert_eq!(updates.last(), Some(&("done".to_string(), None, 3)));
    let job = get(&fx.conn, id)?.unwrap();
    assert_eq!((job.name.as_str(), job.total, job.imported, job.skipped, job.failed), ("Family", 3, 3, 0, 0));
    assert!(job.finished_at.is_some());
    assert_eq!(library_count(&fx.conn), 3);
    assert_eq!(next_job(&fx.conn)?, None);
    let session: String = fx
        .conn
        .query_row("SELECT status FROM imports ORDER BY id DESC LIMIT 1", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    assert_eq!(session, "success");
    // Finished jobs no longer block a new import of the same library.
    assert!(create_photos_import(&fx.conn, &fx.photos, OPTIONS).is_ok());
    Ok(())
}

#[test]
fn pausing_keeps_progress_and_resuming_continues() -> Result<(), String> {
    let mut fx = fixture(4);
    let id = create_photos_import(&fx.conn, &fx.photos, OPTIONS)?;
    // Pause from "another window" once two items are in.
    let other = db::open(&fx.root)?;
    run(&mut fx.conn, &fx.root, id, true, |job| {
        if job.done == 2 && job.status == "running" {
            pause(&other, job.id).unwrap();
        }
    })?;
    let job = get(&fx.conn, id)?.unwrap();
    assert_eq!((job.status.as_str(), job.done, job.imported), ("paused", 2, 2));
    assert_eq!(library_count(&fx.conn), 2);
    assert_eq!(next_job(&fx.conn)?, None, "paused jobs wait");
    assert!(pause(&fx.conn, id).is_err(), "already paused");

    // As after a restart: resume continues from the third item.
    resume(&fx.conn, id)?;
    assert_eq!(next_job(&fx.conn)?, Some(id));
    let mut first_done = None;
    run(&mut fx.conn, &fx.root, id, true, |job| {
        if job.phase.as_deref() == Some("importing") && first_done.is_none() {
            first_done = Some(job.done);
        }
    })?;
    assert_eq!(first_done, Some(2), "nothing is imported twice");
    let job = get(&fx.conn, id)?.unwrap();
    assert_eq!((job.status.as_str(), job.done, job.imported, job.skipped), ("done", 4, 4, 0));
    assert_eq!(library_count(&fx.conn), 4);
    Ok(())
}

#[test]
fn interrupted_jobs_are_picked_up_first() -> Result<(), String> {
    let fx = fixture(1);
    let first = create_photos_import(&fx.conn, &fx.photos, OPTIONS)?;
    let other_source = fx.photos.with_file_name("Other.photoslibrary");
    let second = create_photos_import(&fx.conn, &other_source, OPTIONS)?;
    // The app closed while the second job ran.
    fx.conn
        .execute("UPDATE import_jobs SET status = 'running' WHERE id = ?1", [second])
        .map_err(|e| e.to_string())?;
    assert_eq!(next_job(&fx.conn)?, Some(second));
    cancel(&fx.conn, second)?;
    assert_eq!(next_job(&fx.conn)?, Some(first));
    assert!(resume(&fx.conn, second).is_err(), "cancelled jobs stay cancelled");
    Ok(())
}

#[test]
fn unreachable_sources_fail_and_can_be_retried() -> Result<(), String> {
    let mut fx = fixture(1);
    let missing = fx.photos.with_file_name("Unplugged.photoslibrary");
    let id = create_photos_import(&fx.conn, &missing, OPTIONS)?;
    run(&mut fx.conn, &fx.root, id, true, |_| {})?;
    let job = get(&fx.conn, id)?.unwrap();
    assert_eq!(job.status, "failed");
    assert!(job.error.is_some());
    resume(&fx.conn, id)?;
    let job = get(&fx.conn, id)?.unwrap();
    assert_eq!((job.status.as_str(), job.error), ("queued", None));
    assert_eq!(list(&fx.conn)?.len(), 1);
    Ok(())
}
