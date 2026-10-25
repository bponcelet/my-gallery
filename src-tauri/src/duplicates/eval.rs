//! Duplicates on a real library (not run by default; the database is modified,
//! and items fingerprinted by a previous run are kept):
//! `DUP_COPY=<folder with a copy of library.sqlite> DUP_ROOT=<library> cargo test --release duplicates::eval -- --ignored --nocapture`

use super::*;
use std::{path::PathBuf, time::Instant};

#[test]
#[ignore]
fn duplicates_real_library() {
    let mut conn = crate::db::open(&PathBuf::from(std::env::var("DUP_COPY").expect("DUP_COPY"))).unwrap();
    let root = PathBuf::from(std::env::var("DUP_ROOT").expect("DUP_ROOT"));
    let items: Vec<(i64, String)> = conn
        .prepare("SELECT id, sha256 FROM assets WHERE deleted_at IS NULL AND sha256 IS NOT NULL
             AND id NOT IN (SELECT asset_id FROM asset_fingerprints)")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let started = Instant::now();
    let tx = conn.transaction().unwrap();
    let mut failed = 0;
    for (k, (id, sha)) in items.iter().enumerate() {
        let path = storage::resolve(&root, &storage::small_thumb_key(sha).unwrap());
        match image::open(&path) {
            Ok(image) => store_fingerprint(&tx, *id, &fingerprint(&image)).unwrap(),
            Err(_) => failed += 1,
        }
        if k % 5000 == 0 {
            println!("{k} fingerprints in {:?}", started.elapsed());
        }
    }
    tx.commit().unwrap();
    println!("{} fingerprints ({failed} failed) in {:?}", items.len(), started.elapsed());
    let started = Instant::now();
    let pairs = find_pairs(&mut conn).unwrap();
    println!("{pairs} pairs in {:?}", started.elapsed());
    let started = Instant::now();
    let sets = list_sets(&conn, &root).unwrap();
    let copies = sets.iter().filter(|s| s.kind == "copies").count();
    let extra: usize = sets.iter().map(|s| s.items.len() - 1).sum();
    let bytes: i64 = sets.iter().flat_map(|s| s.items[1..].iter().map(|i| i.file_size.unwrap_or(0))).sum();
    println!(
        "{} sets ({copies} copies, {} shots), {extra} extra items, {:.1} GB, listed in {:?}",
        sets.len(),
        sets.len() - copies,
        bytes as f64 / 1e9,
        started.elapsed()
    );
    for set in sets.iter().step_by((sets.len() / 30).max(1)).take(30) {
        println!(
            "{}: {}",
            set.kind,
            set.items
                .iter()
                .map(|i| format!("{} {}x{} {}KB", i.file_name, i.width.unwrap_or(0), i.height.unwrap_or(0), i.file_size.unwrap_or(0) / 1024))
                .collect::<Vec<_>>()
                .join(" | ")
        );
    }
}
