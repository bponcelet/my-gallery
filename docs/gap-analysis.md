# Gap Analysis — My Gallery vs. Apple Photos (macOS)

Status date: 2026-10-17. This document compares the current state of My Gallery with Apple Photos on macOS, lists the missing features, settings and menu items, and defines the roadmap towards the main differentiator: **offloading the library to S3, external drives and NAS**.

It complements [requirements.md](requirements.md) and [functional-requirements.md](functional-requirements.md) (FR numbers below refer to that document).

Legend: ✅ done · 🟡 partial / placeholder · ❌ missing

---

## 1. Current state

Stack: Tauri 2 + Vue 3 + Rust + SQLite.

Implemented:

- Single library at a configurable location, content-addressed storage (`originals/ab/cd/<sha256>.<ext>`).
- Folder import with SHA-256 exact dedupe and a "New / Already imported" review screen with selection.
- Small (128 px) and medium (512 px) JPEG thumbnails with EXIF orientation.
- Basic EXIF extraction for JPEG (camera, lens, exposure, capture date).
- Grid with Cmd/Ctrl/Shift multi-select and a context menu.
- Detail view with info panel, arrow-key navigation and fullscreen.
- Albums: create, delete, add and remove assets.
- Soft delete with 30-day retention (Recently Deleted).
- Clipboard copy/paste, library merge, library relocation.

The content-addressed layout is a strong foundation for offloading: the SHA-256 is also a natural remote object key and enables dedupe on the remote side.

## 2. Code review findings

| # | Finding | Location |
|---|---|---|
| 1 | Synchronous Tauri commands run on the main thread; `scan_import_sources` hashes every file there and freezes the UI. | `src-tauri/src/lib.rs` |
| 2 | No index on `assets.sha256`: every dedupe check is a full table scan. | schema |
| 3 | Absolute paths stored in `original_path` / `asset_variants.path`: the library is not portable and relocation relies on a string `REPLACE`. Blocks offloading. | schema, `set_library_path` |
| 4 | Videos get thumbnail variant rows for files that are never generated (broken tiles). HEIC passes the extension filter but the `image` crate cannot decode it, so every HEIC import fails. | `import_one`, `is_supported` |
| 5 | No pagination or virtualization: all assets are loaded and rendered at once (FR5.1 not met). | `fetch_assets`, `LibraryView.vue` |
| 6 | Recently Deleted has no Restore; opening a deleted item shows "Asset not found". | `DeletedView.vue`, `DetailView.vue` |
| 7 | Purge removes files before the DB transaction commits. | `purge_deleted_assets` |
| 8 | Rust test `import_execution_persists_assets` does not compile (`&conn` passed where `&mut Connection` is required). | tests |
| 9 | `target/` contained stale paths from a previous location (needs `cargo clean`). | `src-tauri/target` |
| 10 | Thumbnails resized with `FilterType::Nearest` (aliasing). | `import_one` |
| 11 | `csp: null` and `assetProtocol.scope: ["**"]`: the webview can read any file on disk. | `tauri.conf.json` |
| 12 | Inert UI: search box, Years/Months toggles, "Filter By", Duplicates button. Import progress is polled although an `import_progress` event exists. No import cancellation. | views |
| 13 | No schema versioning (ad hoc `ALTER TABLE`, `schema_version` always `"1"`). | `init_db` |
| 14 | Repository hygiene: duplicate Tauri template at repo root, empty `useBackup.ts`, empty `resources/rclone/`, Copilot instructions mandate Tailwind which is not used. | repo |

## 3. Feature gaps

### 3.1 Browsing and navigation

| Feature | Status | Notes |
|---|---|---|
| Years / Months / Days timeline with date headers | 🟡 | Toggles present but inert |
| Zoom slider, square vs. aspect-ratio thumbnails | ❌ | |
| Sort ascending / descending | ❌ | Fixed ascending |
| Filter (Favorites, Edited, Photos, Videos, Keywords) | 🟡 | Placeholder |
| Favorites | ❌ | Needs column + sidebar entry |
| Hidden album (optionally locked) | ❌ | |
| Media-type albums (Videos, Screenshots, RAW, Panoramas, Selfies, Animated…) | ❌ | |
| Recently Saved, Imports history grouped by import session | ❌ | `imports` table exists but is unused by the UI |
| Map / Places | ❌ | GPS not extracted (FR11.2) |
| People & Pets (face clustering) | ❌ | FR11.3 / FR17.2 |
| Memories, Trips, Featured photos | ❌ | |
| Pinned collections, customizable sidebar | ❌ | |
| Quick Look (Space), keyboard grid navigation | ❌ | Required by requirements.md §11 |
| Drag out to Finder / Explorer / other apps | ❌ | |

### 3.2 Viewer

| Feature | Status |
|---|---|
| Full-screen viewer with zoom and pan | 🟡 Fullscreen only |
| Video playback, trim, poster frame | ❌ (FR10) |
| Live Photos / motion photos | ❌ |
| Slideshow with music and transitions | ❌ |
| Editable info panel (title, caption, keywords, location) | ❌ Read-only (FR8.2) |
| Adjust date & time, adjust location (batch) | ❌ |
| Rotate, Duplicate, Hide, Favorite actions | ❌ |
| Text recognition (Live Text), visual look-up | ❌ |

### 3.3 Organization

| Feature | Status |
|---|---|
| Albums | ✅ Basic |
| Rename album, reorder, key photo, sort inside album | ❌ |
| Folders of albums | ❌ |
| Smart albums (rule based) | ❌ (FR8.4) |
| Keywords + keyword manager | ❌ |
| Ratings / flags (cross-platform expectation) | ❌ |
| Duplicates review: merge, keep best | ❌ (FR9) — exact dedupe only at import |

### 3.4 Search

| Feature | Status |
|---|---|
| Search by filename, date, camera, keyword, caption | ❌ Inert input — SQLite FTS5 is the quick win (FR8.3) |
| Search by place, person, object, scene | ❌ Requires GPS, faces, AI tagging (FR17.1) |

### 3.5 Editing (non-destructive)

| Feature | Status |
|---|---|
| Crop, straighten, rotate, flip, aspect presets | ❌ |
| Adjustments: light, color, B&W, white balance, curves, levels, sharpen, noise, vignette | ❌ |
| Filters, auto-enhance, retouch, red-eye | ❌ |
| Revert to original, copy / paste edits | ❌ |
| Edit with external app and re-import | ❌ |
| Sidecar edit storage | ❌ (FR14) |

### 3.6 Import

| Feature | Status |
|---|---|
| Import from one or several folders | ✅ |
| Import from an Apple Photos library (`.photoslibrary`): originals, dates, favorites, hidden, titles, captions, keywords, albums | ✅ (2026-10-18) — edits, Live Photo videos, iCloud-only items and People are not imported |
| Drag and drop onto the window | ❌ (announced on the welcome screen) |
| Devices: camera, SD card, phone | ❌ ImageCaptureCore (macOS), WPD/MTP (Windows) |
| "Delete items after import", "Keep folder organization", "Import into album" | ❌ |
| Copy into library vs. reference in place | ❌ Copy only |
| Formats: HEIC/HEIF, RAW (CR3, NEF, ARW, DNG…), TIFF, GIF, WebP, AVIF, HEVC/ProRes | ❌ Only JPEG and PNG fully work |
| Full EXIF / IPTC / XMP, GPS, timezone | 🟡 JPEG camera fields only (FR8.1) |
| Cancel / pause / resume import | ❌ |

### 3.7 Export and sharing

| Feature | Status |
|---|---|
| Export with format, quality, size, filename pattern, subfolders, location stripping | ❌ (FR13.1) |
| Export unmodified original, export IPTC as XMP | ❌ |
| Share via OS share sheet / email | ❌ |
| Shared albums / shared library | ❌ (FR17.4) |
| Books, cards, calendars | ❌ Low priority |

### 3.8 Library management

| Feature | Status |
|---|---|
| Multiple libraries, choose at launch | ❌ (FR15) |
| Repair library (re-verify files, rebuild thumbnails) | ❌ |
| Library backup / export | ❌ (FR13.2–13.3) |
| Undo / redo for library operations | ❌ |

## 4. Missing settings

Apple Photos exposes **General**, **iCloud** and **Shared Library** tabs. Target panes for My Gallery:

- **General**: library location (✅), default library at launch, autoplay videos, show memories / holiday events, thumbnail style, language.
- **Import**: copy vs. reference, delete source after import, keep folder structure, import duplicates (yes/no), default album, accepted formats.
- **Viewer & Metadata**: sort order, date format, include location when exporting / sharing, write XMP sidecars.
- **Storage**: local cache size and quota, offload policies, storage targets, bandwidth, schedule (see §6).
- **Recently Deleted**: retention period (currently fixed at 30 days).
- **Advanced**: rebuild thumbnails, verify library integrity, export logs, reset.

## 5. Missing menu items

Current menu bar: **App** (Preferences, Quit), **Edit** (standard + Copy/Paste Photo), **Albums** (New Album, Add to Album).

| Menu | Missing items |
|---|---|
| **App** (must be named "My Gallery" on macOS) | About, Hide / Hide Others (macOS), Check for Updates |
| **File** | Import… (⌘⇧I), Export ▸ (Export N Photos…, Export Unmodified Original…), New Album / New Album with Selection / New Smart Album / New Folder, Open / Switch Library, Show in Finder / Explorer, Consolidate, Play Slideshow |
| **Edit** | Select None, Find (⌘F), Copy / Paste Edits, Undo for library operations |
| **Image** | Rotate (⌘R / ⌘⌥R), Favorite (.), Hide (⌘L), Duplicate (⌘D), Delete (⌫), Adjust Date and Time…, Adjust Location…, Revert to Original, Show Edit, Download Original / Keep Locally / Offload Now |
| **View** | Show / Hide Sidebar, Show Info (⌘I), Years / Months / Days / All Photos, Sort ▸, Filter ▸, Zoom In / Out, Square Thumbnails, Show Metadata, Enter Full Screen |
| **Window** | Minimize, Zoom, Transfers / Activity |
| **Help** | Search, Keyboard Shortcuts, Report an Issue |

On Windows there is no app menu: Preferences moves to File/Edit → Settings, and Ctrl replaces ⌘.

## 6. Offload to S3 / external drive / NAS (FR12)

The Apple equivalent is iCloud Photos' **"Optimize Mac Storage"**: thumbnails and a large preview stay local, full-resolution originals live remotely and are downloaded on demand.

### 6.1 Prerequisites

1. **Storage-relative paths**: tables `storage_targets(id, kind, config, volume_id)` and `asset_locations(asset_id, target_id, object_key, state, verified_at, checksum)`. The object key is the existing relative path `originals/ab/cd/<sha256>.<ext>`.
2. **A single original resolver**: views must stop loading `original_path` directly. View, export, edit and share go through one function that returns a local file, from the cache or after a download.
3. **Persistent job queue** in SQLite for uploads, downloads and verification (resumable across restarts), async commands and progress events.
4. **Local large preview** (~2048 px) per asset so offloaded assets still display sharply.
5. **Versioned schema migrations**.

### 6.2 Features

| Area | Features |
|---|---|
| Targets | Local / external drive, NAS (mounted SMB/NFS, SFTP, WebDAV), S3 and S3-compatible (MinIO, Wasabi, Backblaze B2, OVHcloud, Synology C2), later Azure Blob / GCS. Removable drives and NAS identified by a marker file or volume ID, not a drive letter. Credentials in the OS keychain (`keyring` crate). |
| Policies | Keep local storage under X GB or above Y % free; offload items older than N months; never offload favorites or selected albums; per-asset "Keep on this device"; manual "Offload now". |
| Safety | Delete the local copy only after the remote copy is verified (SHA-256: `x-amz-checksum-sha256` on S3, re-hash on NAS). N copies (3-2-1), copy count per asset, scheduled integrity scrub. |
| Transfers | Multipart upload for large videos, retries with backoff, bandwidth limit, schedule (e.g. nights only), pause / resume, Activity window. |
| Restore | Transparent fetch on view / export / edit; "Download originals" for an album or selection; LRU local cache. S3 Glacier / Deep Archive restore requests with notification. |
| UI | Per-thumbnail badge (local / offloaded / uploading / error / target offline), filters (Offloaded, Local only, Not backed up), storage usage per target, clear messages when a NAS or drive is unreachable. |
| Disaster recovery | Periodic DB snapshot pushed to each target (`VACUUM INTO` / SQLite backup API) plus optional per-asset JSON/XMP sidecars; "Rebuild library from target". |
| Optional | Client-side encryption (keep the plaintext hash for dedupe), S3 storage-class choice, cost estimate. |

### 6.3 Transport choice

Recommended: **Apache OpenDAL** (Rust crate), in-process. It covers S3, local filesystem, SFTP, WebDAV, Azure and GCS, with typed errors, progress reporting, no sidecar process and no ~50 MB binary per platform. An SMB-mounted NAS is just a filesystem path. Keep rclone (`resources/rclone/`) only if its 70+ backends become a requirement.

## 7. Roadmap

1. **Phase 1 — Foundations** ✅ (2026-10-17): findings 1–3, 5, 7, 8, 13; split `lib.rs` into modules (`db`, `import`, `media`, `storage`, `commands`).
   - Done: findings 1–10 and 13. `lib.rs` split into `storage`, `db`, `media`, `assets`, `albums`, `import`, `library`, `config`, `commands`, `models`.
   - Schema v3 (`PRAGMA user_version`): library-relative keys (`assets.original_key`, `asset_variants.rel_path`), sha256 / timeline / join indexes. The DB is snapshotted to `backups/` before any migration.
   - Paged API (`count_assets`, `list_assets`, `list_asset_ids`, `get_asset`, `get_asset_neighbors`) scoped to library / album / deleted; `VirtualGrid` renders only visible tiles.
   - Also: Restore from Recently Deleted (album membership kept), safer library relocation, scan progress events, video playback and a placeholder for formats without thumbnails.
   - Remaining from §2: finding 11 (CSP / asset scope), 12 (inert controls, import cancel), 14 (repository hygiene).
2. **Phase 2 — Core parity** ✅ (2026-10-17): timeline, favorites, hidden, restore, rotate, editable info, FTS search, video (ffmpeg sidecar), HEIC/RAW (libheif, LibRaw), export, drag and drop, full menus and settings.
   - Done: Years / Months / Days / All Photos with date headers, zoom, square or fit thumbnails, sort order, filter; Favorites, Hidden, Videos, RAW and Imports (by session) views; non-destructive rotation; editable title, caption, keywords and capture date (batch shift); FTS5 search over names, titles, captions, keywords, camera/lens and dates; export (original or rendered JPEG/PNG, size, quality, naming, Year/Month folders); drag and drop import; import into an album or an album per folder; reference-in-place import; full menu bar; tabbed Settings; keyboard navigation and shortcuts; album rename/delete.
   - Formats without bundled native libraries: HEIC/HEIF/AVIF and RAW decode through the OS (WIC on Windows, `sips`/ImageIO on macOS); RAW uses its embedded JPEG preview first; MP4/MOV date and duration are read from `mvhd`; video poster frames are rendered by the webview. A 2048 px preview is generated for formats the webview cannot display. ffmpeg / libheif / LibRaw remain an option if OS codecs prove insufficient.
   - Schema v4 adds `favorite`, `hidden`, `rotation`, `title`, `caption`, `format`, `import_id`, `thumb_version`, `thumb_failed_at`, `keywords`, `asset_keywords` and `assets_fts`.
   - Not done (moved to Phase 4): Map/Places (GPS), People, Memories, editing adjustments, slideshow, Live Photos, smart albums, folders of albums, locked Hidden album, drag out to other apps, device (camera/phone) import, undo.
   - macOS paths (`sips` decoding, app menu) are implemented but were only tested on Windows.
3. **Phase 3 — Offload v1**: filesystem targets (external drive / NAS mount) first, then S3; verified offload, pinning, badges, Activity window.
   - Decisions (2026-10-17): first target is a Synology NAS over SMB; default mode is **backup** (originals stay local), offload is explicit; no encryption.
   - Done (folder targets: NAS share or external drive): schema v5 (`storage_targets`, `asset_copies`, `assets.offloaded`, `assets.offload_requested`, `libraries.library_uuid`); state-based sync engine (verify → backup → snapshot → offload → recall) running at startup, after imports, on demand and every 10 minutes; SHA-256 verification of every copy; marker file identifying each target (offline / wrong folder detection); re-added targets adopt and verify existing copies; offload only with a verified copy on a reachable target, keeping a local 2048 px preview; on-demand fetch of offloaded originals (viewer video, export, Show in File Manager) into `cache/`; database snapshots on each target (last 5); Storage settings tab, sidebar activity line, ☁ badges, Offloaded / Not Backed Up filters, Offload / Keep Original actions; a target holding the only copy of offloaded originals cannot be removed.
   - Expired Recently Deleted originals now go to the Recycle Bin / Trash instead of being deleted, with a notice at startup.
   - Next: S3-compatible targets (OpenDAL), automatic offload rules (local quota, age, keep favorites), multiple-copy policy, periodic integrity scrub, "rebuild library from a snapshot", cache size limit.
4. **Phase 4 — Advanced**: duplicates review, smart albums, map, editing, faces, memories, multiple libraries.
