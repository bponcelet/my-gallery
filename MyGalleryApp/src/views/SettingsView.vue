<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import { useRoute } from "vue-router";
import { ask, open } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { api, type TargetStatus } from "../api";
import { promptText, rebuildThumbnails } from "../composables/useActions";
import { formatDate, formatFileSize } from "../format";
import { refreshStorage, summary, syncStatus, targets } from "../stores/storage";
import { libraryPath, mergeLibrary, moveLibrary, requireLibraryPath } from "../stores/library";
import { MAX_TILE_SIZE, MIN_TILE_SIZE, settings, updateSettings } from "../stores/settings";

type Tab = "general" | "storage" | "import" | "viewer" | "advanced";
const tabs: Array<{ id: Tab; label: string }> = [
  { id: "general", label: "General" },
  { id: "storage", label: "Storage" },
  { id: "import", label: "Import" },
  { id: "viewer", label: "Viewing" },
  { id: "advanced", label: "Advanced" },
];
const route = useRoute();
const tab = ref<Tab>(tabs.some((t) => t.id === route.query.tab) ? (route.query.tab as Tab) : "general");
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

// --- Storage locations --------------------------------------------------------

const newTargetName = ref("NAS");

async function addTarget() {
  const location = await open({ directory: true, multiple: false, title: "Choose the backup folder (NAS share or drive)" });
  if (!location || Array.isArray(location)) return;
  await withStatus("Adding storage location…", async () => {
    await api.addStorageTarget(requireLibraryPath(), newTargetName.value, location);
    await refreshStorage();
    return "Storage location added. Backup has started.";
  });
}

async function toggleTarget(target: TargetStatus) {
  await api.updateStorageTarget(requireLibraryPath(), target.id, { enabled: !target.enabled });
  await refreshStorage();
}

async function renameTarget(target: TargetStatus) {
  const name = await promptText("Rename Storage Location", target.name, "Rename");
  if (name) {
    await api.updateStorageTarget(requireLibraryPath(), target.id, { name });
    await refreshStorage();
  }
}

async function removeTarget(target: TargetStatus) {
  const confirmed = await ask(
    `Stop using “${target.name}”? Files already copied there are left in place.`,
    { title: "Remove Storage Location", kind: "warning", okLabel: "Remove", cancelLabel: "Cancel" }
  );
  if (!confirmed) return;
  await withStatus("Removing storage location…", async () => {
    await api.removeStorageTarget(requireLibraryPath(), target.id);
    await refreshStorage();
    return `“${target.name}” removed.`;
  });
}

async function syncNow() {
  await api.syncNow();
  status.value = "Backup started.";
}

async function clearCache() {
  await withStatus("Clearing downloaded originals…", async () => {
    await api.clearOriginalCache(requireLibraryPath());
    return "Downloaded originals cleared.";
  });
}

const backupLine = computed(() => {
  const s = summary.value;
  if (!s) return "";
  return `${s.backed_up} of ${s.assets} items backed up · ${s.offloaded} offloaded · ${formatFileSize(s.local_bytes)} of originals on this computer`;
});

onMounted(refreshStorage);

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

    <div v-else-if="tab === 'storage'" class="settings-grid">
      <section class="settings-card wide">
        <h3>Backup and offload</h3>
        <p class="settings-subtitle">
          Every photo and video is copied to each storage location and checked with its SHA-256 checksum. Originals stay on
          this computer unless you choose “Offload Original”: they are then removed locally only once a verified copy is
          reachable, and a preview is kept for viewing.
        </p>
        <p v-if="backupLine" class="settings-path">{{ backupLine }}</p>
        <p v-if="syncStatus?.running" class="settings-subtitle">
          {{ syncStatus.phase }} {{ syncStatus.done }}/{{ syncStatus.total }}
          <template v-if="syncStatus.current"> · {{ syncStatus.current }}</template>
        </p>
        <div v-if="syncStatus?.last_errors.length" class="storage-errors">
          <div v-for="error in syncStatus.last_errors.slice(0, 5)" :key="error">{{ error }}</div>
        </div>
        <div class="detail-actions">
          <button class="primary" :disabled="targets.length === 0" @click="syncNow">Back Up Now</button>
          <button class="ghost" @click="clearCache">Clear Downloaded Originals</button>
        </div>
      </section>

      <section v-for="target in targets" :key="target.id" class="settings-card">
        <h3>
          {{ target.name }}
          <span class="storage-badge" :class="target.online ? (target.enabled ? 'online' : 'paused') : 'offline'">
            {{ !target.enabled ? "Paused" : target.online ? "Online" : "Offline" }}
          </span>
        </h3>
        <div class="settings-path">{{ target.location }}</div>
        <progress :value="target.verified" :max="Math.max(1, target.total)"></progress>
        <p class="settings-subtitle">
          {{ target.verified }} of {{ target.total }} items backed up
          <template v-if="target.last_sync_at"> · last backup {{ formatDate(target.last_sync_at) }}</template>
        </p>
        <p v-if="!target.online && target.offline_reason" class="storage-error">{{ target.offline_reason }}</p>
        <p v-else-if="target.last_error" class="storage-error">{{ target.last_error }}</p>
        <div class="detail-actions">
          <button class="ghost" @click="toggleTarget(target)">{{ target.enabled ? "Pause" : "Resume" }}</button>
          <button class="ghost" @click="renameTarget(target)">Rename</button>
          <button class="ghost" @click="removeTarget(target)">Remove</button>
        </div>
      </section>

      <section class="settings-card">
        <h3>Add a storage location</h3>
        <label class="settings-field">
          <span>Name</span>
          <input v-model="newTargetName" class="detail-select" placeholder="NAS" />
        </label>
        <button class="primary" :disabled="busy || !newTargetName.trim()" @click="addTarget">Choose Folder…</button>
        <p class="settings-subtitle">
          <strong>Synology NAS:</strong> in DSM, create a shared folder (for example <code>MyGallery</code>) under
          Control Panel › Shared Folder and check that SMB is enabled under File Services. On Windows, type
          <code>\\&lt;nas-name&gt;\MyGallery</code> in the address bar of the folder dialog (or pick a mapped
          drive). On a Mac, connect with Finder › Go › Connect to Server (<code>smb://&lt;nas-name&gt;/MyGallery</code>),
          then choose <code>/Volumes/MyGallery</code>.
        </p>
        <p class="settings-subtitle">
          External drives work the same way. When a location is unplugged or the NAS is off, backups wait and nothing is
          offloaded.
        </p>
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
.settings-card.wide {
  grid-column: 1 / -1;
}

.storage-badge {
  margin-left: 8px;
  font-size: 11px;
  font-weight: 700;
  padding: 2px 8px;
  border-radius: 999px;
  vertical-align: middle;
}

.storage-badge.online {
  background: #dcfce7;
  color: #166534;
}

.storage-badge.offline {
  background: #fee2e2;
  color: #991b1b;
}

.storage-badge.paused {
  background: #f1f5f9;
  color: #475569;
}

.storage-error,
.storage-errors {
  margin: 0;
  font-size: 12px;
  color: #b91c1c;
  overflow-wrap: anywhere;
}

progress {
  width: 100%;
}

.settings-field {
  display: flex;
  flex-direction: column;
  gap: 6px;
  font-size: 13px;
  color: #4b5563;
}
</style>
