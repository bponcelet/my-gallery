# My Gallery

A cross-platform (Windows, macOS) photo and video library inspired by Apple Photos, with backup and offload of originals to a NAS or external drive.

Built with Tauri 2 (Rust backend) and Vue 3 + TypeScript (frontend). The library is a folder holding a SQLite database, content-addressed originals and generated thumbnails/previews.

## Development

Prerequisites: Node.js 20+, Rust (stable) and the [Tauri prerequisites](https://tauri.app/start/prerequisites/) for your OS.

```bash
npm install
npm run tauri dev      # run the desktop app (starts Vite and the Rust backend)
npm run tauri build    # build installers
```

`npm run dev` alone only starts the web frontend; it cannot reach the Rust backend.

Checks:

```bash
npx vue-tsc --noEmit                 # frontend type-check
cd src-tauri && cargo test           # backend tests
cd src-tauri && cargo clippy --all-targets
```

## Layout

| Path | Content |
|---|---|
| `src/` | Vue frontend: views, components, composables, stores, typed API (`api.ts`) |
| `src-tauri/src/` | Rust backend: library database and migrations (`db.rs`), assets, import, export, media decoding, thumbnails, storage targets and sync (`sync/`), Tauri commands (`commands.rs`) |
| `docs/` | Requirements, mockups and the gap analysis / roadmap ([docs/gap-analysis.md](docs/gap-analysis.md)) |

## Data

- The app configuration and default library live in the OS app-data folder (`%APPDATA%\be.webemotion.mygalleryapp` on Windows).
- The database is backed up to `backups/` in the library folder before every schema migration.
- Storage locations (NAS share, external drive) receive verified copies of every original and a snapshot of the database in `library-snapshots/`.
