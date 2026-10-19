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
| A | i18n + Language setting; GPS extraction and offline place names; model manager (download, checksum, license display); background analysis queue — **done** | — |
| B | ONNX Runtime; content search (multilingual CLIP) — **done** (scene tags moved to D) | A |
| C | Faces and People — **done** (review suggestions, birthdays and contacts later) | A |
| D | Events — **done** (incl. edits, trips, birthdays) | A (time, places), B (scene tags), C (people) |
| E | Sharing (WhatsApp, drive export, groups, automation setting) — **done** (macOS share sheet later) | C, D |

## 3. Step A — foundations

### 3.1 Language

- `vue-i18n` with `en` and `fr` message files under `src/locales/`; native menu labels use the same messages.
- `Settings.language`: `"system" | "en" | "fr"`; `system` follows `navigator.language`, falling back to English.
- Dates and numbers use `Intl` with the active locale; country names use `Intl.DisplayNames`.
- Backend error messages stay English for now (shown verbatim in notices).

### 3.2 Places

- **GPS extraction:** EXIF GPS IFD (tag `0x8825`: latitude/longitude with N/S/E/W references) for JPEG, HEIC, TIFF-based RAW; ISO 6709 location strings in MP4/MOV (`©xyz`, `com.apple.quicktime.location.ISO6709`); `ZLATITUDE`/`ZLONGITUDE` from Apple Photos imports.
- **Schema v6:** `assets.latitude`, `assets.longitude`, `assets.place_id`, `assets.location_scanned`; table `places (id, name, country_code, country_names, latitude, longitude)` keeping only places actually used.
- **Offline reverse geocoding:** GeoNames `cities1000` dump (CC BY 4.0) without city sections and historical places, bundled as `resources/places/cities.tsv` (161,752 places, 7.8 MB) and `countries.tsv` (country names in every app language), built by `scripts/build-places.mjs`. A 1° grid index makes lookups fast. The place is the largest city whose built-up area (a radius growing with the population) contains the point, else the nearest place within 50 km: the Eiffel Tower is in "Paris", not in the "Paris 16 Passy" district. City names are GeoNames' main names (not translated yet). Attribution in Settings › Analysis.
- Search indexes place and country names (in the active language for countries).
- **Map view:** MapLibre GL JS (BSD-3) with OpenFreeMap vector tiles (OpenStreetMap data, ODbL; free, no account or key; attribution on the map), loaded only while the Map view is open. Photos with coordinates appear as thumbnails, grouped with a count (MapLibre clustering; the newest photo is the cover); clicking a group opens its photos in a photo grid named after its places ("Paris and Brussels", a country, or "N photos"), with a way back to the map; "Photos in View" opens the visible ones the same way; map labels follow the app language; the Info panel has "Show on Map".

### 3.3 Models and analysis queue

- **Model manager** (`model_store.rs`): a pinned catalog (id, file, URL, size, SHA-256, license). Models are downloaded the first time a feature is enabled (not bundled: 100–400 MB) to a `.part` file, verified by size and SHA-256, then renamed; stored in the app data folder (`models/`), per computer. Settings › Analysis lists each model with its size, license link, download progress, cancel and delete. The catalog is empty until Step B adds the first models.
- **Analysis queue** (`analysis/`): state-based like the sync engine. Each analyzer records the version it ran with in `asset_analysis (asset_id, kind, version, analyzed_at, error)` (schema v7); items whose version is missing or older are processed in batches of 16, each item in its own transaction. Errors are recorded and not retried until the version changes. Analyzers get the best local image (original, else preview, else thumbnail), so offloaded items are analyzed too. Place names run first (from the originals' GPS data).
- **Engine:** background thread, first run 5 s after startup, then when woken (imports, merges, settings, model downloads) or every 15 minutes. Pause (setting, checked between batches) and pause on battery power (Windows `GetSystemPowerStatus`, macOS `pmset`; checked every minute) unless "Continue on battery power" is on. Status in the sidebar activity line (after backup runs) and in Settings › Analysis.
- **ONNX Runtime** through the `ort` crate (MIT/Apache), execution providers DirectML (Windows), CoreML (macOS), CPU fallback: added with Step B, where the first model can verify it.

## 4. Step B — content search

- **Runtime:** ONNX Runtime 1.28 through `ort` 2.0.0-rc.13 (rc.14 needs Rust 1.92), CPU execution provider, statically linked prebuilt binaries. The Windows binaries always link DirectML: `build.rs` delay-loads `DirectML.dll`, so the app never needs it (the int8 models run best on the CPU anyway). Like the rest of the app, it needs the Visual C++ runtime.
- **Models** (setting *Content search*, off by default; 217 MB downloaded once from Hugging Face URLs pinned to a commit, checked by SHA-256):
  - image: OpenAI CLIP ViT-B/32 vision encoder, 8-bit (`Xenova/clip-vit-base-patch32`, `vision_model_quantized.onnx`, 89 MB, MIT);
  - text: `sentence-transformers/clip-ViT-B-32-multilingual-v1`, 8-bit (`model_qint8_arm64.onnx`, 135 MB, Apache 2.0) + its tokenizer and the 768→512 projection (`2_Dense`), applied after mean pooling.
- **Quality check** (ignored test `semantic::eval`, 380 real photos): 8-bit and full-precision image embeddings agree (median cosine 0.97) and gave results of similar quality, so the 8-bit models are used (4× smaller). Image encoding takes 14 ms per photo on the CPU (decoding takes longer); a full analysis of 380 photos took 100 s in a debug build.
- **Analyzer** `content` (version 1): best local image at 512 px → CLIP preprocessing (shortest edge 224, bicubic, center crop) → unit 512-d embedding stored as f16 in `asset_embeddings (asset_id, model, vector)` (schema v8).
- **Matching:** raw CLIP scores are close together and their level depends on the query, so a fixed threshold does not work. An item matches when its score is at least **0.05 above the query's baseline** (25th percentile over the library; 0.20 below 50 items). Tuned on the real library: queries for absent things (food, documents, screenshots) return nothing; frequent ones (monkeys, waterfalls) keep their many matches. Single French words are weaker than English ones ("singe" finds nothing, "un singe" works).
- **Search:** content matches are added to the text search results (`text OR content`, within the current view and filters), still sorted by date. The query embedding (cached) takes ~0.5 s the first time the text model loads, then searches take ~13 ms. The library's embeddings stay in memory (2 KB per item), reloaded when they change (at most every 10 s during analysis).
- **Later:** scene tags (zero-shot labels for filters and event titles) come with Step D; result ranking by relevance could be offered as a sort option.

## 5. Step C — people

- **Models** (setting *People*, off by default; 39 MB downloaded once from the OpenCV model zoo pinned to commit `47534e2`, checked by SHA-256): YuNet 2023mar face detector (MIT) and SFace 2021dec recognizer (Apache 2.0), both run with ONNX Runtime following OpenCV's `FaceDetectorYN` / `FaceRecognizerSF`.
- **Pipeline** (analyzer `faces`, version 1): best local image at 1600 px → YuNet at 640 px on the whole image, plus 2×2 overlapping tiles of a 1280 px version for large images (small faces in group photos), merged with non-maximum suppression → faces with score ≥ 0.9 and at least 40 px → 5-landmark similarity alignment to the 112×112 ArcFace template → SFace 128-d embedding (stored as f16) + a 160 px crop in `faces/` of the library.
- **Tuning** (ignored test `faces::eval`, 380 real photos, 48 detected faces): at score ≥ 0.8 YuNet also finds monkey faces (0.83–0.88), so the threshold is YuNet's usual 0.9 (people scored 0.90–0.94). Clustering at cosine 0.4 merged two different people; 0.45 and 0.5 separated them. Detection takes ~60 ms per photo and embedding ~7 ms per face in a release build.
- **Grouping** (`organize`, after each analysis run): a new face joins the person whose average face is ≥ 0.5 similar (unless the user removed it from that person); remaining faces are linked at ≥ 0.5, strongest links first, and two groups merge only if their average faces are ≥ 0.45 similar (prevents chains of look-alikes); groups of ≥ 3 faces become unnamed people.
- **Schema v9:** `faces (asset_id, box 0–1, score, embedding, crop_key, person_id, confirmed)`, `people (name, key_face_id, hidden)`, `face_rejections (face_id, person_id)`.
- **UI:** People in the sidebar (when on) with named people, then unnamed ones (Add Name), hidden people; a person's page shows their photos (rename there); naming someone with an existing name offers to merge; Info panel lists the faces of a photo with their names, Add Name and "Not <name>"; searching a name (start of any word) finds that person's photos.
- **Privacy:** off by default with an explanation; Settings › Analysis › Delete All Face Data removes faces, people, corrections and crops and turns People off; names are not in the text index; snapshots copied to storage targets have all face tables emptied and are vacuumed (tested: the name is absent from the file).
- **Later:** "Is this Emma?" review of uncertain faces, key photo choice, face boxes on the photo, birthdays and contacts (Step E), re-analysis keeping user corrections when the model version changes.

## 6. Step D — events

- **Segmentation** (`events::refresh`, at the end of each analysis run when the library changed — a signature of visible items, dates, places and embeddings): visible items sorted by capture time (offset-aware); a new event starts after a gap of more than 3 h, or more than 1 h when the next photo is more than 30 km away; events need at least 5 photos. On the real library (380 photos) 3, 4 and 6 h gave the same 5 events; 2 h split a day out in two.
- **Kind** (when content search is on): the event's average CLIP image embedding is compared with 24 prompts ("a photo of a birthday party with a cake and candles", beach, hiking, waterfall, wildlife, restaurant…); the best kind is kept when it scores ≥ 0.04 above the average kind. Real events scored +0.064 to +0.129 (waterfall, wildlife). The cover is the photo closest to the average (the middle photo without embeddings). Scene tags per photo were not needed.
- **Place:** the most frequent named place of the event's photos. **People:** named, visible people in the event, most present first (read when listing).
- **Titles** are composed by the UI in the app language: user title, else "Kind · Place", the kind, the place, or the date — e.g. "Animaux sauvages · Ubud". Dates use the capture's wall-clock day.
- **Stability:** a rebuilt event takes over the old event it overlaps by at least half, keeping its id and user title.
- **Schema v10:** `events (title, kind, place_id, start_at, end_at, cover_asset_id, asset_count)`, `event_assets`, `meta` (derived-data state).
- **UI:** Events in the sidebar: cards by year with cover, title, dates, count and people; an event page shows its photos with Rename and Automatic Title.
- **Edits** (schema v11): merge with the previous/next event, split at a selected photo, remove photos from an event. An edited event becomes `manual`: rebuilds keep its photos (minus deleted or hidden ones) and only segment the other photos; removed photos are recorded in `event_exclusions` and stay out of automatic events.
- **Trips** (`events::trips`, rebuilt with events; needs GPS): home is the place with photos on the most days; events at least 100 km from home, consecutive with breaks under 36 h, form a trip when there are at least 2 of them over at least 2 days (events without GPS can sit inside a trip but not start or end one). Named after the main place (≥ 50 % of located photos) or else the country. Titles by the UI: "Weekend in Annecy" (at most 3 days including a Saturday or Sunday) or "Trip to Indonesia" ("Week-end à Annecy", "Voyage : Indonésie"). Trips keep their id and user title across rebuilds. Shown above the events, with trip pages.
- **Birthdays:** people have an optional birthday (`YYYY-MM-DD` or `--MM-DD`), set on their page. An event whose days include the birthday of a named person appearing in it is titled "Emma’s Birthday" / "Anniversaire d’Emma" (unless the user titled it).
- **Later:** ages ("Emma’s 7th birthday"), choosing home manually.

## 7. Step E — sharing

- **Share dialog** (event and trip pages, selection toolbar, context menu, suggestions): count, previews, and two ways out. Hidden and deleted photos are always left out (checked again by the backend). Nothing is ever sent by the app.
- **WhatsApp** (≤ 100 items, WhatsApp's limit per message): photos re-encoded at 2048 px JPEG (quality 85, no metadata, so no location), videos copied as they are (a warning above 100 MB), into the app cache (`share/`, cleaned after 2 days). On Windows the system share window (WinRT `DataTransferManager` with `IDataTransferManagerInterop` for the desktop window) opens with the files: WhatsApp Desktop is listed as an app and through its recent chats. Tested: the window lists WhatsApp; it was closed without sending. On macOS and Linux the folder opens instead, to drag the files into WhatsApp (`NSSharingServicePicker` is a later step).
- **Folder or drive export:** `<YYYY-MM-DD> <title>/` with `photos/` (originals, full quality), `thumbs/` (640 px) and a self-contained `index.html` (grid, viewer with previous/next, keyboard, download, videos, light/dark) in the app language; works offline in any browser. Existing exports are never overwritten.
- **Groups** (People view; schema v12 `person_groups`, `person_group_members`): named people grouped as Family, Friends…, each with an automation setting: **Off**, **Suggest** (events of the last 30 days where a member appears are proposed in Events), **Prepare** (the WhatsApp copies of the members' photos are also prepared in advance, for events up to 100 photos). The share dialog can then share only the photos where members appear, or the whole event.
- **Suggestions** (`share_suggestions`, created after each analysis run): "Share “Emma’s Birthday” with Family?" with Share and Not Now; shared or dismissed suggestions are not offered again; turning a group off drops its open suggestions. "Delete All Face Data" also deletes groups' members and suggestions.

## 8. Open questions

- Model hosting for downloads (GitHub release assets of this project vs. upstream URLs).
- Exact WhatsApp size limits to target (verify at implementation time).
