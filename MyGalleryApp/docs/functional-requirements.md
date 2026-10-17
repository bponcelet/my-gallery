# Functional Requirements — Media Library Application (MVP + Full)

This document lists the functional requirements (FR) for the cross-platform media library application. It includes both **MVP requirements** and **future/extended requirements** to guide long-term development.

---

# 1. MVP Functional Requirements

The MVP focuses on core ingestion, storage, deduplication, and browsing.

## FR1 — Library Management

* FR1.1: Create a new library at a chosen filesystem location.
* FR1.2: Open an existing library.
* FR1.3: Validate folder structure and DB schema on load.
* FR1.4: Maintain library metadata (creation date, version, path).

## FR2 — Import

* FR2.1: Import photos/videos from a selected folder.
* FR2.2: Recursively scan all subdirectories.
* FR2.3: Filter supported formats (JPEG, PNG, HEIC optional, MP4, MOV).
* FR2.4: Compute SHA‑256 hash for each file.
* FR2.5: Extract basic metadata (dimensions, media type, file size).
* FR2.6: Store originals inside library using hash-based sharding.
* FR2.7: Skip exact duplicates (hash match) automatically.
* FR2.8: Generate small & medium thumbnails during import.
* FR2.9: Report progress (files scanned, files imported, skipped duplicates).

## FR3 — Deduplication (MVP: Exact Only)

* FR3.1: Detect duplicates based on file hash.
* FR3.2: Do not store second copies of files.
* FR3.3: Show import summary indicating duplicates detected/skipped.

## FR4 — Thumbnail Generation

* FR4.1: Generate small thumbnail (e.g., 128px on longest edge).
* FR4.2: Generate medium thumbnail (e.g., 512px).
* FR4.3: Store thumbnails in sharded directory structure mirroring originals.
* FR4.4: Support retrieval of thumbnail by asset hash.

## FR5 — Browsing UI

* FR5.1: Display virtualized grid of thumbnails.
* FR5.2: Load thumbnails lazily for visible items.
* FR5.3: Provide smooth scrolling experience for large libraries.
* FR5.4: Clicking an item opens a details pane.
* FR5.5: Support basic sorting by date created (metadata).

## FR6 — Asset Retrieval

* FR6.1: Fetch paginated asset metadata.
* FR6.2: Retrieve thumbnails on demand.
* FR6.3: Retrieve full details for a single asset.

## FR7 — Stability & Data Integrity

* FR7.1: Handle partial imports gracefully.
* FR7.2: Ensure database integrity (WAL mode enabled).
* FR7.3: Ensure library remains readable after crash.

---

# 2. Extended Functional Requirements (Post‑MVP)

These requirements define the full vision for the application beyond the MVP.

## FR8 — Advanced Metadata & Search

* FR8.1: Extract full EXIF/metadata (camera, model, GPS, timestamp).
* FR8.2: Allow editing of metadata: title, tags, rating, description.
* FR8.3: Support full‑text search (filename, tags, descriptions).
* FR8.4: Provide smart albums (Recent, Favorites, By Camera, etc.).

## FR9 — Perceptual Deduplication

* FR9.1: Generate perceptual hashes (pHash/dHash) for images.
* FR9.2: Generate visual fingerprints for videos.
* FR9.3: Suggest near‑duplicates with similarity score.
* FR9.4: UI to review & confirm grouping/merging of near‑duplicates.

## FR10 — Video Handling

* FR10.1: Generate poster frames.
* FR10.2: Generate low‑resolution preview clips.
* FR10.3: Support video playback inside preview panel.

## FR11 — Browsing Enhancements

* FR11.1: Timeline view (group by month/year).
* FR11.2: Map view based on GPS metadata.
* FR11.3: Search by people (face clustering).
* FR11.4: Smart filtering (camera model, focal length, file type).

## FR12 — Cloud Offload

* FR12.1: Connect to multiple cloud storage providers (S3, Azure, Synology, etc.).
* FR12.2: Offload originals to cloud and keep only thumbnails locally.
* FR12.3: Show placeholder thumbnails for offloaded assets.
* FR12.4: Restore assets on demand.
* FR12.5: Manage bandwidth, retries, resumed transfers.
* FR12.6: Detect and avoid cloud duplicates.

## FR13 — Backup & Export

* FR13.1: Export selected photos/videos with metadata.
* FR13.2: Export entire library in portable format.
* FR13.3: Backup library (DB + originals + thumbs).

## FR14 — Editing & Processing

* FR14.1: Non-destructive editing (crop, rotate, auto-enhance).
* FR14.2: Save edits as sidecar files.

## FR15 — Multi‑Library Support

* FR15.1: Manage multiple libraries.
* FR15.2: Switch libraries from UI.
* FR15.3: Import from one library into another.

## FR16 — Plugin Architecture

* FR16.1: Register new cloud connectors.
* FR16.2: Register additional metadata processors.
* FR16.3: Allow third‑party thumbnail generators.

---

# 3. Future Nice‑to‑Have Requirements

* FR17.1: AI tagging (objects, scenes).
* FR17.2: Face recognition with local-only processing.
* FR17.3: Duplicate scene detection in videos.
* FR17.4: Collaborative albums / local network sharing.

---

# 4. Glossary & Definitions

* **Original**: The full-resolution media file imported.
* **Thumbnail**: A smaller derived image for fast preview.
* **Hash**: SHA‑256 identification used for exact dedupe.
* **Perceptual Hash**: A simplified signature used for near‑duplicate detection.
* **Placeholder**: Local lightweight file representing a cloud‑offloaded asset.
* **Library**: A folder containing a database, originals, thumbnails, and config.

---

# 5. Next Steps

* Integrate this FR document with the MVP project plan.
* Convert into issues or epics for project management.
* Define acceptance tests based on each FR.
