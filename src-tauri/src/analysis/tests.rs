use super::*;
use crate::{
    assets::{self, Disposal},
    import::{import_one, ImportContext, ImportOutcome},
    models::ImportCandidate,
};
use std::{
    cell::Cell,
    sync::atomic::{AtomicU64, Ordering},
};
use tempfile::{tempdir, TempDir};

/// Records the average gray level of each item; fails on chosen items.
struct GrayAnalyzer {
    version: i64,
    fail_on: Option<i64>,
    calls: AtomicU64,
}

impl GrayAnalyzer {
    fn new(version: i64) -> Self {
        Self { version, fail_on: None, calls: AtomicU64::new(0) }
    }
}

impl Analyzer for GrayAnalyzer {
    fn kind(&self) -> &'static str {
        "gray"
    }
    fn version(&self) -> i64 {
        self.version
    }
    fn ready(&self, _settings: &Settings) -> bool {
        true
    }
    fn analyze(&self, conn: &Connection, root: &Path, item: &AnalysisItem) -> Result<(), String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail_on == Some(item.asset_id) {
            return Err("unreadable".into());
        }
        let image = item.image(root, 64)?.to_luma8();
        let mean = image.pixels().map(|p| p.0[0] as u64).sum::<u64>() / image.pixels().len() as u64;
        conn.execute("UPDATE assets SET caption = ?1 WHERE id = ?2", (format!("gray {mean}"), item.asset_id))
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

struct Fixture {
    _temp: TempDir,
    root: std::path::PathBuf,
    conn: Connection,
    ids: Vec<i64>,
}

/// A library with three imported PNGs of different shades.
fn fixture() -> Fixture {
    let temp = tempdir().unwrap();
    let root = temp.path().join("library");
    storage::ensure_layout(&root).unwrap();
    let mut conn = db::create(&root).unwrap();
    let mut ids = Vec::new();
    for shade in [10u8, 128, 250] {
        let source = temp.path().join(format!("shade-{shade}.png"));
        image::GrayImage::from_pixel(40, 30, image::Luma([shade])).save(&source).unwrap();
        let candidate = ImportCandidate {
            source_path: storage::path_string(&source),
            sha256: media::compute_sha256(&source).unwrap(),
            media_type: "image".into(),
            file_name: None,
        };
        match import_one(&mut conn, &root, &candidate, ImportContext::default()).unwrap() {
            ImportOutcome::Imported(id) | ImportOutcome::Duplicate(id) => ids.push(id),
        }
    }
    Fixture { _temp: temp, root, conn, ids }
}

#[test]
fn analyzes_each_item_once_per_version() -> Result<(), String> {
    let mut fx = fixture();
    let analyzer = GrayAnalyzer::new(1);
    assert_eq!(pending_count(&fx.conn, &analyzer)?, 3);

    let mut progress = Vec::new();
    let finished = Cell::new(0);
    let on_finished = || finished.set(finished.get() + 1);
    let run = run_analyzer(&mut fx.conn, &fx.root, &analyzer, &|| true, |done, total| progress.push((done, total)), on_finished)?;
    assert_eq!(run, AnalyzerRun { analyzed: 3, failed: 0, stopped: false });
    assert_eq!(finished.get(), 1);
    assert_eq!(progress.last(), Some(&(3, 3)));
    assert_eq!(pending_count(&fx.conn, &analyzer)?, 0);
    let captions: Vec<Option<String>> = fx
        .ids
        .iter()
        .map(|&id| assets::get(&fx.conn, &fx.root, id).map(|a| a.unwrap().caption))
        .collect::<Result<_, _>>()?;
    assert_eq!(captions, vec![Some("gray 10".into()), Some("gray 128".into()), Some("gray 250".into())]);

    // Nothing to do again; a new version analyzes everything again.
    let run = run_analyzer(&mut fx.conn, &fx.root, &analyzer, &|| true, |_, _| {}, on_finished)?;
    assert_eq!(run.analyzed, 0);
    assert_eq!(finished.get(), 1, "nothing new to finish");
    assert_eq!(pending_count(&fx.conn, &GrayAnalyzer::new(2))?, 3);
    Ok(())
}

#[test]
fn failures_are_recorded_and_not_retried() -> Result<(), String> {
    let mut fx = fixture();
    let analyzer = GrayAnalyzer { fail_on: Some(fx.ids[1]), ..GrayAnalyzer::new(1) };
    let run = run_analyzer(&mut fx.conn, &fx.root, &analyzer, &|| true, |_, _| {}, || {})?;
    assert_eq!((run.analyzed, run.failed), (2, 1));
    let error: Option<String> = fx
        .conn
        .query_row("SELECT error FROM asset_analysis WHERE asset_id = ?1", [fx.ids[1]], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    assert_eq!(error.as_deref(), Some("unreadable"));
    run_analyzer(&mut fx.conn, &fx.root, &analyzer, &|| true, |_, _| {}, || {})?;
    assert_eq!(analyzer.calls.load(Ordering::SeqCst), 3, "the failed item is not retried");
    Ok(())
}

#[test]
fn stops_between_batches_and_resumes() -> Result<(), String> {
    let mut fx = fixture();
    let analyzer = GrayAnalyzer::new(1);
    let run = run_analyzer(&mut fx.conn, &fx.root, &analyzer, &|| false, |_, _| {}, || {})?;
    assert_eq!(run, AnalyzerRun { analyzed: 0, failed: 0, stopped: true });

    // Allowed for one batch only.
    let batches = Cell::new(0);
    let once = || {
        batches.set(batches.get() + 1);
        batches.get() == 1
    };
    let run = run_analyzer(&mut fx.conn, &fx.root, &analyzer, &once, |_, _| {}, || {})?;
    assert!(run.stopped);
    assert_eq!(run.analyzed, 3, "a batch holds up to {BATCH_SIZE} items");
    Ok(())
}

#[test]
fn offloaded_and_deleted_items() -> Result<(), String> {
    let mut fx = fixture();
    // An offloaded original is analyzed from its thumbnail.
    let original = fx
        .conn
        .query_row("SELECT original_key FROM assets WHERE id = ?1", [fx.ids[2]], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    std::fs::remove_file(storage::resolve(&fx.root, &original)).map_err(|e| e.to_string())?;
    fx.conn
        .execute("UPDATE assets SET offloaded = 1 WHERE id = ?1", [fx.ids[2]])
        .map_err(|e| e.to_string())?;
    // Recently deleted items are skipped.
    assets::soft_delete(&mut fx.conn, &[fx.ids[0]])?;

    let analyzer = GrayAnalyzer::new(1);
    let run = run_analyzer(&mut fx.conn, &fx.root, &analyzer, &|| true, |_, _| {}, || {})?;
    assert_eq!((run.analyzed, run.failed), (2, 0));
    let caption = assets::get(&fx.conn, &fx.root, fx.ids[2])?.unwrap().caption.unwrap();
    let mean: u64 = caption.trim_start_matches("gray ").parse().map_err(|_| caption.clone())?;
    assert!((245..=255).contains(&mean), "thumbnail of the light image: {caption}");
    Ok(())
}

#[test]
fn purging_an_asset_removes_its_analysis() -> Result<(), String> {
    let mut fx = fixture();
    run_analyzer(&mut fx.conn, &fx.root, &GrayAnalyzer::new(1), &|| true, |_, _| {}, || {})?;
    assets::soft_delete(&mut fx.conn, &[fx.ids[0]])?;
    assets::purge_deleted(&mut fx.conn, &fx.root, true, 30, Disposal::Delete)?;
    let rows: i64 = fx
        .conn
        .query_row("SELECT COUNT(*) FROM asset_analysis", [], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    assert_eq!(rows, 2);
    Ok(())
}
