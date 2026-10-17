<script setup lang="ts">
import { ref } from "vue";
import { open } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { rebuildThumbnails } from "../composables/useActions";
import { libraryPath, mergeLibrary, moveLibrary } from "../stores/library";
import { MAX_TILE_SIZE, MIN_TILE_SIZE, settings, updateSettings } from "../stores/settings";

type Tab = "general" | "import" | "viewer" | "advanced";
const tabs: Array<{ id: Tab; label: string }> = [
  { id: "general", label: "General" },
  { id: "import", label: "Import" },
  { id: "viewer", label: "Viewing" },
  { id: "advanced", label: "Advanced" },
];
const tab = ref<Tab>("general");
const status = ref("");
const busy = ref(false);

async function withStatus(running: string, task: () => Promise<string>) {
  busy.value = true;
  status.value = running;
  try {
    status.value = await task();
  } catch (error) {
    status.value = String(error);
  } finally {
    busy.value = false;
  }
}

async function chooseLibraryLocation() {
  const selection = await open({ directory: true, multiple: false, title: "Select a library location" });
  if (!selection || Array.isArray(selection)) return;
  await withStatus("Moving library…", async () => `Library moved to ${await moveLibrary(selection)}.`);
}

async function mergeLibraryFrom() {
  const selection = await open({ directory: true, multiple: false, title: "Select a library to merge" });
  if (!selection || Array.isArray(selection)) return;
  await withStatus("Merging libraries…", async () => `Merged ${await mergeLibrary(selection)} new items.`);
}

async function rebuild() {
  await withStatus("Rebuilding thumbnails…", async () => {
    await rebuildThumbnails();
    return "Thumbnails rebuilt.";
  });
}

function revealLibrary() {
  if (libraryPath.value) void revealItemInDir(libraryPath.value);
}
</script>

<template>
  <div class="library-view">
    <header class="topbar">
      <div class="topbar-left">
        <div class="breadcrumb">Settings</div>
        <div class="view-toggle">
          <button
            v-for="entry in tabs"
            :key="entry.id"
            class="pill"
            :class="{ active: tab === entry.id }"
            @click="tab = entry.id"
          >
            {{ entry.label }}
          </button>
        </div>
      </div>
      <div class="topbar-center"></div>
      <div class="topbar-right"></div>
    </header>

    <div v-if="tab === 'general'" class="settings-grid">
      <section class="settings-card">
        <h3>Library location</h3>
        <div class="settings-path">{{ libraryPath || "Not set" }}</div>
        <p class="settings-subtitle">
          Moving the library to another folder, external drive or NAS share copies every file, then removes the old location.
        </p>
        <div class="detail-actions">
          <button class="primary" :disabled="busy" @click="chooseLibraryLocation">Change Location…</button>
          <button class="ghost" @click="revealLibrary">Show in File Manager</button>
        </div>
      </section>
      <section class="settings-card">
        <h3>Merge another library</h3>
        <p class="settings-subtitle">Imports the photos of another My Gallery library. Duplicates are skipped.</p>
        <button class="ghost" :disabled="busy" @click="mergeLibraryFrom">Merge Library…</button>
      </section>
      <section class="settings-card">
        <h3>Recently Deleted</h3>
        <label class="settings-field">
          <span>Keep deleted items for</span>
          <select
            class="detail-select"
            :value="settings.deleted_retention_days"
            @change="updateSettings({ deleted_retention_days: Number(($event.target as HTMLSelectElement).value) })"
          >
            <option :value="7">7 days</option>
            <option :value="14">14 days</option>
            <option :value="30">30 days</option>
            <option :value="60">60 days</option>
            <option :value="90">90 days</option>
          </select>
        </label>
      </section>
    </div>

    <div v-else-if="tab === 'import'" class="settings-grid">
      <section class="settings-card">
        <h3>Importing</h3>
        <label class="option">
          <input
            type="checkbox"
            :checked="settings.copy_files_on_import"
            @change="updateSettings({ copy_files_on_import: ($event.target as HTMLInputElement).checked })"
          />
          Copy items to the library
        </label>
        <p class="settings-subtitle">
          When unchecked, imported files are referenced where they are (like Photos with “Copy items to the Photos library” off).
          Thumbnails are still stored in the library.
        </p>
      </section>
      <section class="settings-card">
        <h3>Supported formats</h3>
        <p class="settings-subtitle">
          JPEG, PNG, GIF, WebP, TIFF, BMP, HEIC/HEIF, AVIF, camera RAW (CR2, CR3, NEF, ARW, DNG, ORF, RW2, RAF…) and
          video (MP4, MOV, M4V, MKV, WebM, AVI…). HEIC and RAW use the codecs of the operating system; on Windows install
          the HEIF/HEVC and Raw Image extensions from the Microsoft Store if they are missing.
        </p>
      </section>
    </div>

    <div v-else-if="tab === 'viewer'" class="settings-grid">
      <section class="settings-card">
        <h3>Grid</h3>
        <label class="option">
          <input
            type="checkbox"
            :checked="settings.square_thumbnails"
            @change="updateSettings({ square_thumbnails: ($event.target as HTMLInputElement).checked })"
          />
          Square thumbnails (crop to fill)
        </label>
        <label class="option">
          <input
            type="checkbox"
            :checked="settings.newest_first"
            @change="updateSettings({ newest_first: ($event.target as HTMLInputElement).checked })"
          />
          Show newest items first
        </label>
        <label class="settings-field">
          <span>Thumbnail size</span>
          <input
            type="range"
            :min="MIN_TILE_SIZE"
            :max="MAX_TILE_SIZE"
            step="10"
            :value="settings.tile_size"
            @change="updateSettings({ tile_size: Number(($event.target as HTMLInputElement).value) })"
          />
        </label>
      </section>
      <section class="settings-card">
        <h3>Videos</h3>
        <label class="option">
          <input
            type="checkbox"
            :checked="settings.autoplay_videos"
            @change="updateSettings({ autoplay_videos: ($event.target as HTMLInputElement).checked })"
          />
          Play videos automatically in the viewer
        </label>
      </section>
    </div>

    <div v-else class="settings-grid">
      <section class="settings-card">
        <h3>Thumbnails</h3>
        <p class="settings-subtitle">
          Regenerates every thumbnail and preview from the originals, and retries videos that failed. Can take a while for large libraries.
        </p>
        <button class="ghost" :disabled="busy" @click="rebuild">Rebuild Thumbnails</button>
      </section>
    </div>

    <div v-if="status" class="settings-status">{{ status }}</div>
  </div>
</template>

<style scoped>
.settings-field {
  display: flex;
  flex-direction: column;
  gap: 6px;
  font-size: 13px;
  color: #4b5563;
}
</style>
