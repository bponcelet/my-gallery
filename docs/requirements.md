# Requirements — My Gallery Application

## 1. Purpose & Scope

This document defines the requirements for the "My Gallery" cross-platform media library application. It provides a shared understanding of the MVP feature set, architecture, and delivery expectations. The scope covers native desktop apps for Windows and macOS delivered via Tauri + Vue, along with a Rust backend and supporting services required to ingest, store, deduplicate, and browse images and videos.

## 2. Vision Summary

"My Gallery" empowers users to consolidate personal photos and videos into a single, high-integrity library with performant browsing and a modern native feel. The MVP emphasises:

- Reliable ingestion of large media collections from the filesystem.
- Robust storage with exact duplicate prevention.
- Responsive browsing UI with lazy-loading thumbnails.
- Clear, user-friendly flows inspired by the provided mockups.

## 3. Target Platforms & Technology

- **Desktop Targets:** Windows 11+, macOS Sonoma+.
- **Shell:** Tauri 2.x for native window, menu, updater, file system APIs.
- **Frontend:** Vue 3 + TypeScript, Vite build pipeline, optional utility-first styling (TailwindCSS) consistent with design system.
- **Backend/Core:** Rust for library management, import pipelines, hashing, database access.
- **Database:** SQLite (bundled with library folder, WAL enabled).
- **Media Processing:** `image` crate for thumbnails, `ffmpeg` (via `ffmpeg-next` or similar) for video metadata and poster frames.

## 4. Reference Documents & Assets

- Functional baseline in [functional-requirements.md](functional-requirements.md). Treat numbered FR items as canonical acceptance criteria.
- UI inspiration from screenshots contained in [mockups](mockups) (see attachment bundle).
- Product README at repository root for quickstart instructions.

## 5. User Roles

- **Primary User (Photographer/Home user):** Imports photos & videos, reviews duplicates, browses library.
- **System:** Performs hashing, metadata extraction, thumbnail generation, dedupe, and persists metadata.

No additional roles are required for the MVP.

## 6. Functional Requirements Overview

The MVP functional requirements are grouped as follows. Implementation must adhere to the detailed wording in the functional requirements document.

### FR1 Library Management

1. Allow creating a new library at a user-specified location (FR1.1).
2. Support opening an existing library and validating its structure and DB schema (FR1.2 – FR1.3).
3. Store library metadata (creation date, schema version, path) in SQLite (FR1.4).

### FR2 Import Pipeline

1. Let users select folders for import; recursively scan subdirectories (FR2.1 – FR2.2).
2. Filter supported file types: JPEG, PNG, HEIC (optional), MP4, MOV (FR2.3).
3. Compute SHA-256 hash, extract metadata, and write entries into the library DB and file layout (FR2.4 – FR2.6).
4. Generate sharded storage layout for originals and derived thumbnails (FR2.6).
5. Skip duplicates based on existing hashes and capture import statistics (FR2.7 – FR2.9).

### FR3 Deduplication

1. Exact dedupe only (hash match) with automatic skipping (FR3.1 – FR3.3).

### FR4 Thumbnail Generation

1. Produce small (≈128px) and medium (≈512px) thumbnails for images and video poster frames (FR4.1 – FR4.4).

### FR5 Browsing UI

1. Render a virtualized grid of thumbnails with smooth scrolling (FR5.1 – FR5.3).
2. Provide an asset preview modal/details pane on click (FR5.4).
3. Enable sorting by picture date (FR5.5).

### FR6 Asset Retrieval

1. Serve paginated asset metadata to the UI (FR6.1).
2. Supply thumbnails and full asset details on demand (FR6.2 – FR6.3).

### FR7 Stability & Integrity

1. Ensure import resiliency (resume/rollback), enforce SQLite WAL, and recoverability after crashes (FR7.1 – FR7.3).

Extended requirements (FR8+) are backlog features; design architecture with an eye toward future expansion.

## 7. Non-Functional Requirements

- **Performance:** Import pipeline should sustain ≥10 files/sec on typical consumer SSD with hashing and thumbnailing. UI scrolling should maintain ≥45 FPS for 5,000 thumbnails.
- **Reliability:** Avoid loss of metadata or originals during normal operation. Transactions must rollback on failures.
- **Security:** No network access in MVP. Validate user-supplied paths; avoid executing arbitrary file content. Follow OS sandbox guidelines (Gatekeeper/Code Signing on macOS).
- **Usability:** Align UI copy/design with mockups. Provide progress feedback during imports, including counts of total files scanned, imported, duplicates skipped.
- **Internationalisation:** English-only for MVP, but keep strings in a central module for future localisation.

## 8. System Architecture

### 8.1 High-Level Components

- **Frontend (Vue):** Implements UI shell, routing, import wizard, gallery grid, asset preview. Communicates with Rust backend via Tauri commands/events.
- **Rust Core Library:** Provides library management, hashing, metadata extraction, thumbnail generation, DB persistence, background tasks.
- **SQLite Database:** Stores assets, imports, thumbnails, library metadata. Use `rusqlite` or `sqlx`.
- **Filesystem Storage:** Organises originals/thumbnails using hash-based sharding (e.g., `HH/HH/FullHash.ext`).

### 8.2 Command Surface

- Tauri commands for: `create_library`, `open_library`, `import_directory`, `list_assets`, `get_asset_detail`, `get_thumbnail`, `get_import_status`.
- Event channels for progress updates during import (files processed, duplicates skipped, errors).

### 8.3 Background Task Handling

- Use `tokio` runtime (multi-thread) for import pipeline.
- Queue operations per library to avoid concurrent write conflicts.
- Throttle thumbnail generation to reduce CPU spikes.

## 9. Data Model (Initial)

_Table: `libraries`_
- `id` (PK)
- `path`
- `created_at`
- `schema_version`

_Table: `assets`_
- `id` (PK)
- `sha256`
- `media_type` (enum: `image`, `video`)
- `original_path`
- `width`, `height`
- `duration` (nullable)
- `file_size`
- `captured_at` (nullable)
- `imported_at`

_Table: `asset_variants`_
- `id` (PK)
- `asset_id` (FK)
- `variant_type` (enum: `small_thumb`, `medium_thumb`, `original`)
- `path`

_Table: `imports`_
- `id` (PK)
- `library_id`
- `started_at`
- `completed_at`
- `files_scanned`
- `files_imported`
- `duplicates_skipped`
- `status` (enum: `running`, `success`, `failed`)

Additional tables (EXIF, tags, albums) reserved for post-MVP.

## 10. User Flows

1. **Create/Open Library**
   - Frontend prompts for location. Rust backend creates folder tree: `/library.sqlite`, `/originals`, `/thumbs-small`, `/thumbs-medium`, `/logs`.
   - On open, backend validates structure and migrates schema if needed.

2. **Import Media**
   - User selects folder(s) (mockup 1). Backend scans recursively, filters supported files, and enqueues jobs.
   - For each file: hash, metadata extraction, dedupe check, copy to library store, generate thumbnails, update DB, emit progress.
   - Completion summary dialog shows counts plus any errors (mockup 2).

3. **Browse Library**
   - Default view shows newest items first (mockup 3). Virtualized grid fetches thumbnails lazily.
   - Selecting an asset opens detail view or modal with metadata, preview, and controls (mockup 2/3).

4. **First-Run Empty State**
   - Display welcome screen with quick-start guidance (mockup 4). Provide button to start import.

## 11. UI Requirements (MVP)

- Match macOS/Windows native window chrome via Tauri (titlebar, menus).
- Side navigation replicates sections: Library, Map, Recently Saved, Recently Deleted (placeholder), Utilities (Duplicates, Imports), Albums, Projects.
- Toolbar includes zoom slider, view mode toggles (Years/Months/All Photos), search box.
- Import screen shows two sections: "Already Imported" (thumbnails greyed) and "New Photos" (selectable). Provide "Import Selected" button plus progress indicator.
- Provide filter dropdown (`Filter By: All Items`) aligning with mockup.
- Support keyboard navigation: arrow keys for grid, Enter for preview.
- Ensure accessibility: focus outlines, alt text from filename or metadata.

## 12. Operational Requirements

- Provide CLI/dev commands:
  - `pnpm install`, `pnpm tauri dev`, `pnpm tauri build` for frontend + shell.
  - `cargo build`, `cargo test` for Rust core.
- Provide seed script or sample asset set for manual QA.
- Logging: structured logs to file per library (`logs/app.log`).
- Telemetry disabled by default.

## 13. Testing Strategy

- Unit tests for Rust hashing, metadata extraction, DB migrations, thumbnail generation.
- Integration tests simulating import runs using fixture directories.
- UI component tests (Vue + Vitest) for gallery grid, import wizard steps.
- End-to-end tests via Playwright or Tauri runner (post-MVP optional).

## 14. Delivery Milestones (Suggested)

1. **Milestone A – Library Core**
   - Implement folder structure, SQLite schema, Tauri command scaffolding.
   - Verify create/open flows.

2. **Milestone B – Import & Dedup**
   - Build hashing pipeline, metadata extraction, storage sharding, duplicate avoidance, progress events.

3. **Milestone C – Thumbnails & Browsing UI**
   - Implement thumbnail generation, gallery grid with virtualization, preview modal.

4. **Milestone D – Polishing & Stability**
   - Error handling, import summary, settings persistence, tests, packaging.

## 15. Backlog & Future Considerations

Track FR8–FR17 items for post-MVP roadmap. Design data model to support extended metadata, perceptual hashes, cloud connectors, and plugin architecture.

## 16. Definition of Done (Per Feature)

- Requirements from FR doc satisfied.
- Automated tests updated/passing (Rust unit/integration, Vue unit).
- Manual QA checklist completed (import sample, browse, duplicate detection).
- Documentation updated (README, changelog, user docs as needed).
- Build artifacts (Windows .msi, macOS .app/.dmg) produced without errors.

## 17. Open Questions

- Confirm inclusion of HEIC support in MVP (license/legal implications).
- Determine bundling strategy for `ffmpeg` on Windows/macOS.
- Decide on Tailwind vs. other CSS strategy.
- Define approach for storing per-asset EXIF data (inline vs. separate table) if early metadata fields required.

## 18. Glossary

- **Asset:** Imported photo or video managed by the library.
- **Variant:** Derived file (thumbnail) tied to an asset.
- **Library:** Structured folder containing database, originals, thumbnails, logs.
- **Import Job:** Bounded batch of files processed together.
- **Perceptual Hash:** Future capability for near-duplicate detection, not in MVP.

## 19. References

- Functional requirements: [functional-requirements.md](functional-requirements.md)
- Mockups: [mockups](mockups)
- Tauri documentation: https://tauri.app/
- Vue 3 documentation: https://vuejs.org/

---

This requirements document should be treated as the primary guide for implementation and coordination across GitHub agents.
