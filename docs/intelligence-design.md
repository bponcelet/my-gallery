# Design — Places, Content Search, People, Events and Sharing

Status: draft, 2026-10-18. Covers the "intelligence" features that build on each other: knowing **where** a photo was taken, **what** it shows, **who** is in it, which photos form an **event**, and **sharing** an event with the people in it.

## 1. Decisions

| Topic | Decision |
|---|---|
| Distribution | The app must be distributable: every model, library and dataset must allow redistribution (MIT, Apache 2.0, CC BY…). Non-commercial models (e.g. InsightFace) are excluded. |
| Processing | On the user's computer only. No photo, face or embedding leaves the device for analysis. |
| Sharing channels | WhatsApp for small events (through the OS share sheet), USB drive / folder export with a browsable HTML gallery for large events. No server, no Synology dependency. |
| Automation | A per-group setting: **Off**, **Suggest**, **Prepare**. Nothing is sent without a user action (WhatsApp offers no unattended sending anyway). |
| Language | The UI, search and generated titles follow the app language setting (System / English / Français to start). |

## 2. Steps

| Step | Content | Depends on |
|---|---|---|
| A | i18n + Language setting; GPS extraction and offline place names; ONNX Runtime; model manager (download, checksum, license display); background analysis queue | — |
| B | Content search (multilingual CLIP) | A |
| C | Faces and People | A |
| D | Events | A (time, places), B (scene tags), C (people) |
| E | Sharing (WhatsApp, drive export, groups, automation setting) | C, D |

## 3. Step A — foundations

### 3.1 Language

- `vue-i18n` with `en` and `fr` message files under `src/locales/`; native menu labels use the same messages.
- `Settings.language`: `"system" | "en" | "fr"`; `system` follows `navigator.language`, falling back to English.
- Dates and numbers use `Intl` with the active locale; country names use `Intl.DisplayNames`.
- Backend error messages stay English for now (shown verbatim in notices).

### 3.2 Places

- **GPS extraction:** EXIF GPS IFD (tag `0x8825`: latitude/longitude with N/S/E/W references) for JPEG, HEIC, TIFF-based RAW; ISO 6709 location strings in MP4/MOV (`©xyz`, `com.apple.quicktime.location.ISO6709`); `ZLATITUDE`/`ZLONGITUDE` from Apple Photos imports.
- **Schema v6:** `assets.latitude`, `assets.longitude`, `assets.place_id`; table `places (id, name, admin1, country_code, latitude, longitude)` keeping only places actually used.
- **Offline reverse geocoding:** nearest city from the GeoNames `cities1000` dump (≈130,000 places, CC BY 4.0), shipped as a compact binary resource (name, country, admin1, lat/lon). A grid index makes lookups O(1). Attribution in Settings › About.
- Search indexes place and country names (in the active language for countries).
- Map view (later): needs map tiles; OpenStreetMap tiles have a usage policy that forbids heavy use by distributed apps without a tile provider, so a provider choice is required first.

### 3.3 Model runtime and analysis queue

- **ONNX Runtime** through the `ort` crate (MIT/Apache), execution providers: DirectML (Windows), CoreML (macOS), CPU fallback.
- **Model manager:** models are downloaded the first time a feature is enabled (not bundled: 100–400 MB), from a pinned URL with SHA-256 verification, stored in the app data folder. Settings shows each model's name, size and license.
- **Analysis queue:** state-based like the sync engine: for each analysis kind, assets whose `analysis_version` is below the current one are processed in the background, from the local thumbnail/preview (so offloaded originals are analyzed too). Progress in the sidebar activity line; pause, and pause on battery.

## 4. Step B — content search

- **Models:** OpenAI CLIP ViT-B/32 image encoder (MIT) + `sentence-transformers/clip-ViT-B-32-multilingual-v1` text encoder (Apache 2.0, 50+ languages incl. French). Alternative if quality requires: Google SigLIP multilingual (Apache 2.0).
- **Storage:** one 512-d embedding per asset, quantized to `f16` (1 KB/asset) in `asset_embeddings (asset_id, model, vector BLOB)`.
- **Search:** text query → embedding → cosine similarity over all embeddings in memory (100,000 × 512 × f16 ≈ 100 MB; < 50 ms). Combined with the FTS search: FTS matches first, then semantic matches above a threshold.
- **Scene tags:** zero-shot classification of each embedding against a curated, translated vocabulary (≈300 labels: beach, snow, birthday cake, wedding, concert, document, screenshot…) stored as `asset_tags (asset_id, tag, score)`; used for filters and event titles.

## 5. Step C — people

- **Models:** YuNet face detector (MIT) + SFace face recognizer (Apache 2.0), from the OpenCV model zoo (ONNX).
- **Pipeline:** detect faces on a 1024–2048 px image → align with the 5 landmarks → 128-d embedding → quality filter (size, blur, pose) → incremental clustering (cosine distance, agglomerative with a conservative threshold) → suggestions.
- **Schema:** `faces (id, asset_id, box, landmarks, embedding, quality, person_id NULL, assignment: auto|confirmed|rejected)`, `people (id, name, key_face_id, birthday, contact, hidden)`, `person_groups (id, name)` + membership.
- **UI (like Photos):** People view with key photos; unnamed clusters to name; "Is this Emma?" review; merge, split, "Not this person", remove face; search and filter by person; birthday and contact fields.
- **Privacy (biometric data under GDPR):** off by default; enabling explains what is computed and that it stays on the device; "Delete all face data"; face data is excluded from storage-target backups and database snapshots sent to targets.

## 6. Step D — events

- **Segmentation:** sort by capture time; split where the gap exceeds an adaptive threshold (larger than the typical gap of the surrounding photos, bounded between 2 and 12 hours), and where the place changes by more than a few kilometers. Keep groups of at least N photos.
- **Labelling:** title from people, scene tags and place, e.g. "Emma's birthday · 12 May 2026" (person birthday + cake/candles tags), "Weekend in Annecy", "Beach day". Titles are generated in the active language.
- **Schema:** `events (id, title, title_is_custom, start_at, end_at, place_id, kind)`, `event_assets`.
- **UI:** Events view (cards like Months), event detail with people present; rename, merge, split, remove photos; regenerated events never override user edits.

## 7. Step E — sharing

- **Share to WhatsApp:** resize photos (longest edge 2048 px, JPEG) and videos within WhatsApp's media limits, then open the OS share sheet with the files: Windows `DataTransferManager` (WhatsApp Desktop is a share target), macOS `NSSharingServicePicker`. The user picks the chat. Fallback: export to a folder and open it.
- **Export to Drive:** folder per event (`2026-05-12 Emma's birthday/`) with full-quality files and a self-contained `index.html` gallery (thumbnails, viewer, download links) usable offline in any browser.
- **Groups and suggestions:** groups of people (Family, Friends…). For an event, the app shows who appears and suggests the matching group. Setting per group: Off / Suggest (notification with preview) / Prepare (batch or export ready, one click to share).
- **Safety rules:** hidden photos are never shared; a preview is always shown; optionally only photos where a member of the group appears.

## 8. Open questions

- Model hosting for downloads (GitHub release assets of this project vs. upstream URLs).
- Map tile provider for the Map view.
- Exact WhatsApp size limits to target (verify at implementation time).
