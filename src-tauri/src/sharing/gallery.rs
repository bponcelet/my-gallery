//! Exports photos to a folder with a self-contained `index.html` gallery
//! that works offline in any browser (USB drives, shared folders).
//!
//! ```text
//! 2026-05-12 Emma's birthday/
//!   index.html
//!   photos/   full-quality originals
//!   thumbs/   640 px previews
//! ```

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::{export, media, storage, sync};

const THUMB_EDGE: u32 = 640;

/// Texts of the page, in the app language (from the UI).
#[derive(Deserialize, Clone, Debug, Default)]
pub struct GalleryText {
    pub title: String,
    pub subtitle: String,
    pub count: String,
    pub download: String,
    pub close: String,
    pub previous: String,
    pub next: String,
    pub language: String,
}

#[derive(Serialize)]
struct GalleryItem {
    photo: String,
    thumb: String,
    video: bool,
    name: String,
}

/// A folder name that does not exist yet under `parent`.
fn new_folder(parent: &Path, name: &str) -> PathBuf {
    let candidate = parent.join(name);
    if !candidate.exists() {
        return candidate;
    }
    (2..).map(|n| parent.join(format!("{name} ({n})"))).find(|p| !p.exists()).expect("unbounded search")
}

struct Item {
    id: i64,
    file_name: String,
    sha256: String,
    media_type: String,
    rotation: i64,
    date: String,
}

fn load(conn: &Connection, ids: &[i64]) -> Result<Vec<Item>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, file_name, sha256, COALESCE(media_type, 'image'), rotation, COALESCE(captured_at, imported_at, '')
             FROM assets WHERE id = ?1",
        )
        .map_err(|e| format!("Read photos: {e}"))?;
    let mut items = Vec::new();
    for id in ids {
        items.push(
            stmt.query_row([id], |row| {
                Ok(Item {
                    id: row.get(0)?,
                    file_name: row.get(1)?,
                    sha256: row.get(2)?,
                    media_type: row.get(3)?,
                    rotation: row.get(4)?,
                    date: row.get(5)?,
                })
            })
            .map_err(|e| format!("Read photo {id}: {e}"))?,
        );
    }
    items.sort_by(|a, b| a.date.cmp(&b.date).then(a.id.cmp(&b.id)));
    Ok(items)
}

/// A 640 px preview: from the original, else from the library thumbnail.
fn write_thumb(root: &Path, item: &Item, original: &Path, dest: &Path) -> Result<(), String> {
    if item.media_type != "video" {
        let exif = media::read_exif(original).unwrap_or_default();
        if let Ok(decoded) = media::decode_image(original, &exif, Some(THUMB_EDGE)) {
            let image = media::fit_within(&media::rotate_quarters(decoded.image, item.rotation), THUMB_EDGE);
            return media::write_jpeg(&image, dest, 82);
        }
    }
    let thumbnail = storage::resolve(root, &storage::medium_thumb_key(&item.sha256)?);
    fs::copy(&thumbnail, dest).map(|_| ()).map_err(|e| format!("Copy preview: {e}"))
}

/// Exports the shareable items among `asset_ids` into a new folder of
/// `parent`; returns the folder.
pub fn export_gallery(
    conn: &Connection,
    root: &Path,
    asset_ids: &[i64],
    parent: &Path,
    text: &GalleryText,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<PathBuf, String> {
    if !parent.is_dir() {
        return Err(format!("{} is not a folder", parent.display()));
    }
    let ids = super::shareable(conn, asset_ids, None)?;
    if ids.is_empty() {
        return Err("Nothing to export".into());
    }
    let items = load(conn, &ids)?;
    let day = items[0].date.get(..10).unwrap_or("").to_string();
    let name = export::sanitize(format!("{day} {}", text.title).trim());
    let folder = new_folder(parent, &name);
    let (photos, thumbs) = (folder.join("photos"), folder.join("thumbs"));
    for dir in [&photos, &thumbs] {
        fs::create_dir_all(dir).map_err(|e| format!("Create {}: {e}", dir.display()))?;
    }
    let total = items.len() as u64;
    let mut entries = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let original = sync::local_original(conn, root, item.id)?;
        let stem = export::sanitize(export::file_stem(&item.file_name));
        let ext = original.extension().and_then(|e| e.to_str()).unwrap_or("jpg").to_lowercase();
        let dest = export::unique_path(&photos, &stem, &ext);
        fs::copy(&original, &dest).map_err(|e| format!("Copy {}: {e}", item.file_name))?;
        let thumb_name = format!("{:04}.jpg", index + 1);
        if let Err(err) = write_thumb(root, item, &original, &thumbs.join(&thumb_name)) {
            eprintln!("[gallery] preview of {}: {err}", item.file_name);
        }
        let file_name = dest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        entries.push(GalleryItem {
            photo: format!("photos/{file_name}"),
            thumb: format!("thumbs/{thumb_name}"),
            video: item.media_type == "video",
            name: file_name,
        });
        on_progress(index as u64 + 1, total);
    }
    fs::write(folder.join("index.html"), page(text, &entries)?).map_err(|e| format!("Write gallery: {e}"))?;
    Ok(folder)
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn page(text: &GalleryText, items: &[GalleryItem]) -> Result<String, String> {
    // JSON inside <script>: "</" must not end the script element.
    let data = serde_json::to_string(items).map_err(|e| e.to_string())?.replace("</", "<\\/");
    let labels = serde_json::to_string(&serde_json::json!({
        "download": text.download, "close": text.close, "previous": text.previous, "next": text.next,
    }))
    .map_err(|e| e.to_string())?
    .replace("</", "<\\/");
    Ok(PAGE
        .replace("{{lang}}", &escape_html(&text.language))
        .replace("{{title}}", &escape_html(&text.title))
        .replace("{{subtitle}}", &escape_html(&text.subtitle))
        .replace("{{count}}", &escape_html(&text.count))
        .replace("{{labels}}", &labels)
        .replace("{{items}}", &data))
}

const PAGE: &str = r#"<!doctype html>
<html lang="{{lang}}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{{title}}</title>
<style>
  :root { color-scheme: light dark; --bg: #f6f7fb; --fg: #111827; --muted: #6b7280; --card: #e5e7eb; }
  @media (prefers-color-scheme: dark) { :root { --bg: #0b1020; --fg: #f3f4f6; --muted: #9ca3af; --card: #1f2937; } }
  * { box-sizing: border-box; }
  body { margin: 0; font-family: system-ui, -apple-system, "Segoe UI", sans-serif; background: var(--bg); color: var(--fg); }
  header { padding: 32px 24px 16px; max-width: 1400px; margin: 0 auto; }
  h1 { margin: 0 0 6px; font-size: 28px; }
  .meta { color: var(--muted); font-size: 14px; }
  main { display: grid; grid-template-columns: repeat(auto-fill, minmax(180px, 1fr)); gap: 6px; padding: 8px 24px 40px; max-width: 1400px; margin: 0 auto; }
  main button { position: relative; padding: 0; border: 0; background: var(--card); aspect-ratio: 1; cursor: zoom-in; overflow: hidden; border-radius: 6px; }
  main img { width: 100%; height: 100%; object-fit: cover; display: block; }
  main .play { position: absolute; inset: auto 8px 8px auto; background: rgba(0,0,0,.6); color: #fff; border-radius: 12px; padding: 2px 8px; font-size: 12px; }
  #viewer { position: fixed; inset: 0; background: rgba(0,0,0,.94); display: none; align-items: center; justify-content: center; }
  #viewer.open { display: flex; }
  #stage img, #stage video { max-width: 100vw; max-height: calc(100vh - 64px); display: block; }
  .bar { position: fixed; top: 0; left: 0; right: 0; display: flex; gap: 8px; justify-content: flex-end; padding: 12px; }
  .bar a, .bar button, .nav { background: rgba(255,255,255,.14); color: #fff; border: 0; border-radius: 8px; padding: 8px 14px; font-size: 14px; cursor: pointer; text-decoration: none; }
  .nav { position: fixed; top: 50%; transform: translateY(-50%); font-size: 22px; padding: 12px 16px; }
  #prev { left: 12px; } #next { right: 12px; }
  #name { position: fixed; bottom: 12px; left: 0; right: 0; text-align: center; color: #d1d5db; font-size: 13px; }
</style>
</head>
<body>
<header>
  <h1>{{title}}</h1>
  <div class="meta">{{subtitle}}</div>
  <div class="meta">{{count}}</div>
</header>
<main id="grid"></main>
<div id="viewer" role="dialog">
  <div class="bar"><a id="download" download></a><button id="close"></button></div>
  <button class="nav" id="prev"></button><div id="stage"></div><button class="nav" id="next"></button>
  <div id="name"></div>
</div>
<script>
const items = {{items}};
const labels = {{labels}};
const grid = document.getElementById("grid"), viewer = document.getElementById("viewer"), stage = document.getElementById("stage");
const download = document.getElementById("download");
download.textContent = labels.download;
document.getElementById("close").textContent = labels.close;
document.getElementById("prev").textContent = "‹"; document.getElementById("prev").title = labels.previous;
document.getElementById("next").textContent = "›"; document.getElementById("next").title = labels.next;
let current = -1;
items.forEach((item, index) => {
  const button = document.createElement("button");
  const img = document.createElement("img");
  img.loading = "lazy"; img.src = item.thumb; img.alt = item.name;
  button.appendChild(img);
  if (item.video) { const badge = document.createElement("span"); badge.className = "play"; badge.textContent = "▶"; button.appendChild(badge); }
  button.addEventListener("click", () => show(index));
  grid.appendChild(button);
});
function show(index) {
  current = (index + items.length) % items.length;
  const item = items[current];
  stage.innerHTML = "";
  const media = document.createElement(item.video ? "video" : "img");
  media.src = item.photo;
  if (item.video) { media.controls = true; media.autoplay = true; } else { media.alt = item.name; }
  stage.appendChild(media);
  download.href = item.photo;
  document.getElementById("name").textContent = item.name + " · " + (current + 1) + "/" + items.length;
  viewer.classList.add("open");
}
function close() { viewer.classList.remove("open"); stage.innerHTML = ""; current = -1; }
document.getElementById("close").addEventListener("click", close);
document.getElementById("prev").addEventListener("click", () => show(current - 1));
document.getElementById("next").addEventListener("click", () => show(current + 1));
viewer.addEventListener("click", (event) => { if (event.target === viewer) close(); });
document.addEventListener("keydown", (event) => {
  if (current < 0) return;
  if (event.key === "Escape") close();
  if (event.key === "ArrowLeft") show(current - 1);
  if (event.key === "ArrowRight") show(current + 1);
});
</script>
</body>
</html>
"#;
