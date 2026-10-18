<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import { useRoute } from "vue-router";
import { useI18n } from "vue-i18n";
import { ask, open } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { api, type TargetStatus } from "../api";
import { locatePlaces, promptText, rebuildThumbnails } from "../composables/useActions";
import { formatDate, formatFileSize } from "../format";
import { LOCALES } from "../i18n";
import { refreshStorage, summary, syncStatus, targets } from "../stores/storage";
import { libraryPath, mergeLibrary, moveLibrary, requireLibraryPath } from "../stores/library";
import { MAX_TILE_SIZE, MIN_TILE_SIZE, settings, updateSettings } from "../stores/settings";

type Tab = "general" | "storage" | "import" | "viewer" | "advanced";
const tabs: Tab[] = ["general", "storage", "import", "viewer", "advanced"];
const { t } = useI18n();
const route = useRoute();
const tab = ref<Tab>(tabs.includes(route.query.tab as Tab) ? (route.query.tab as Tab) : "general");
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
  const selection = await open({ directory: true, multiple: false, title: t("settings.location.pick") });
  if (!selection || Array.isArray(selection)) return;
  await withStatus(t("settings.location.moving"), async () =>
    t("settings.location.moved", { path: await moveLibrary(selection) })
  );
}

async function mergeLibraryFrom() {
  const selection = await open({ directory: true, multiple: false, title: t("settings.merge.pick") });
  if (!selection || Array.isArray(selection)) return;
  await withStatus(t("settings.merge.running"), async () =>
    t("settings.merge.done", { n: await mergeLibrary(selection) })
  );
}

async function rebuild() {
  await withStatus(t("settings.advanced.rebuilding"), async () => {
    await rebuildThumbnails();
    return t("settings.advanced.rebuilt");
  });
}

async function findPlaces() {
  busy.value = true;
  try {
    await locatePlaces();
  } finally {
    busy.value = false;
  }
}

// --- Storage locations --------------------------------------------------------

const newTargetName = ref("NAS");

async function addTarget() {
  const location = await open({ directory: true, multiple: false, title: t("settings.storage.pickFolder") });
  if (!location || Array.isArray(location)) return;
  await withStatus(t("settings.storage.adding"), async () => {
    await api.addStorageTarget(requireLibraryPath(), newTargetName.value, location);
    await refreshStorage();
    return t("settings.storage.added");
  });
}

async function toggleTarget(target: TargetStatus) {
  await api.updateStorageTarget(requireLibraryPath(), target.id, { enabled: !target.enabled });
  await refreshStorage();
}

async function renameTarget(target: TargetStatus) {
  const name = await promptText(t("settings.storage.renameTitle"), target.name, t("common.rename"));
  if (name) {
    await api.updateStorageTarget(requireLibraryPath(), target.id, { name });
    await refreshStorage();
  }
}

async function removeTarget(target: TargetStatus) {
  const confirmed = await ask(t("settings.storage.removeConfirm", { name: target.name }), {
    title: t("settings.storage.removeTitle"),
    kind: "warning",
    okLabel: t("common.remove"),
    cancelLabel: t("common.cancel"),
  });
  if (!confirmed) return;
  await withStatus(t("settings.storage.removing"), async () => {
    await api.removeStorageTarget(requireLibraryPath(), target.id);
    await refreshStorage();
    return t("settings.storage.removed", { name: target.name });
  });
}

async function syncNow() {
  await api.syncNow();
  status.value = t("settings.storage.backupStarted");
}

async function clearCache() {
  await withStatus(t("settings.storage.clearingCache"), async () => {
    await api.clearOriginalCache(requireLibraryPath());
    return t("settings.storage.cacheCleared");
  });
}

const backupLine = computed(() => {
  const s = summary.value;
  if (!s) return "";
  return t("settings.storage.summary", {
    backedUp: s.backed_up,
    total: s.assets,
    offloaded: s.offloaded,
    size: formatFileSize(s.local_bytes),
  });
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
        <div class="breadcrumb">{{ $t("settings.title") }}</div>
        <div class="view-toggle">
          <button
            v-for="entry in tabs"
            :key="entry"
            class="pill"
            :class="{ active: tab === entry }"
            @click="tab = entry"
          >
            {{ $t(`settings.tabs.${entry}`) }}
          </button>
        </div>
      </div>
      <div class="topbar-center"></div>
      <div class="topbar-right"></div>
    </header>

    <div v-if="tab === 'general'" class="settings-grid">
      <section class="settings-card">
        <h3>{{ $t("settings.language.title") }}</h3>
        <label class="settings-field">
          <span>{{ $t("settings.language.label") }}</span>
          <select
            class="detail-select"
            :value="settings.language"
            @change="updateSettings({ language: ($event.target as HTMLSelectElement).value })"
          >
            <option value="system">{{ $t("settings.language.system") }}</option>
            <option v-for="locale in LOCALES" :key="locale.id" :value="locale.id">{{ locale.name }}</option>
          </select>
        </label>
      </section>
      <section class="settings-card">
        <h3>{{ $t("settings.location.title") }}</h3>
        <div class="settings-path">{{ libraryPath || $t("common.notSet") }}</div>
        <p class="settings-subtitle">{{ $t("settings.location.text") }}</p>
        <div class="detail-actions">
          <button class="primary" :disabled="busy" @click="chooseLibraryLocation">{{ $t("settings.location.change") }}</button>
          <button class="ghost" @click="revealLibrary">{{ $t("common.showInFileManager") }}</button>
        </div>
      </section>
      <section class="settings-card">
        <h3>{{ $t("settings.merge.title") }}</h3>
        <p class="settings-subtitle">{{ $t("settings.merge.text") }}</p>
        <button class="ghost" :disabled="busy" @click="mergeLibraryFrom">{{ $t("settings.merge.button") }}</button>
      </section>
      <section class="settings-card">
        <h3>{{ $t("settings.deleted.title") }}</h3>
        <label class="settings-field">
          <span>{{ $t("settings.deleted.keepFor") }}</span>
          <select
            class="detail-select"
            :value="settings.deleted_retention_days"
            @change="updateSettings({ deleted_retention_days: Number(($event.target as HTMLSelectElement).value) })"
          >
            <option v-for="days in [7, 14, 30, 60, 90]" :key="days" :value="days">
              {{ $t("settings.deleted.days", { n: days }) }}
            </option>
          </select>
        </label>
      </section>
    </div>

    <div v-else-if="tab === 'storage'" class="settings-grid">
      <section class="settings-card wide">
        <h3>{{ $t("settings.storage.title") }}</h3>
        <p class="settings-subtitle">{{ $t("settings.storage.text") }}</p>
        <p v-if="backupLine" class="settings-path">{{ backupLine }}</p>
        <p v-if="syncStatus?.running" class="settings-subtitle">
          {{ syncStatus.phase && syncStatus.phase !== "idle" ? $t(`storage.phases.${syncStatus.phase}`) : "" }}
          {{ syncStatus.done }}/{{ syncStatus.total }}
          <template v-if="syncStatus.current"> · {{ syncStatus.current }}</template>
        </p>
        <div v-if="syncStatus?.last_errors.length" class="storage-errors">
          <div v-for="error in syncStatus.last_errors.slice(0, 5)" :key="error">{{ error }}</div>
        </div>
        <div class="detail-actions">
          <button class="primary" :disabled="targets.length === 0" @click="syncNow">{{ $t("settings.storage.backUpNow") }}</button>
          <button class="ghost" @click="clearCache">{{ $t("settings.storage.clearCache") }}</button>
        </div>
      </section>

      <section v-for="target in targets" :key="target.id" class="settings-card">
        <h3>
          {{ target.name }}
          <span class="storage-badge" :class="target.online ? (target.enabled ? 'online' : 'paused') : 'offline'">
            {{
              !target.enabled
                ? $t("settings.storage.paused")
                : target.online
                  ? $t("settings.storage.online")
                  : $t("settings.storage.offline")
            }}
          </span>
        </h3>
        <div class="settings-path">{{ target.location }}</div>
        <progress :value="target.verified" :max="Math.max(1, target.total)"></progress>
        <p class="settings-subtitle">
          {{ $t("settings.storage.progress", { verified: target.verified, total: target.total }) }}
          <template v-if="target.last_sync_at">
            · {{ $t("settings.storage.lastBackup", { date: formatDate(target.last_sync_at) }) }}
          </template>
        </p>
        <p v-if="!target.online && target.offline_reason" class="storage-error">{{ target.offline_reason }}</p>
        <p v-else-if="target.last_error" class="storage-error">{{ target.last_error }}</p>
        <div class="detail-actions">
          <button class="ghost" @click="toggleTarget(target)">
            {{ target.enabled ? $t("common.pause") : $t("common.resume") }}
          </button>
          <button class="ghost" @click="renameTarget(target)">{{ $t("common.rename") }}</button>
          <button class="ghost" @click="removeTarget(target)">{{ $t("common.remove") }}</button>
        </div>
      </section>

      <section class="settings-card">
        <h3>{{ $t("settings.storage.addTitle") }}</h3>
        <label class="settings-field">
          <span>{{ $t("settings.storage.name") }}</span>
          <input v-model="newTargetName" class="detail-select" placeholder="NAS" />
        </label>
        <button class="primary" :disabled="busy || !newTargetName.trim()" @click="addTarget">
          {{ $t("settings.storage.chooseFolder") }}
        </button>
        <p class="settings-subtitle">{{ $t("settings.storage.nasHelp") }}</p>
        <p class="settings-subtitle">{{ $t("settings.storage.drivesHelp") }}</p>
      </section>
    </div>

    <div v-else-if="tab === 'import'" class="settings-grid">
      <section class="settings-card">
        <h3>{{ $t("settings.importing.title") }}</h3>
        <label class="option">
          <input
            type="checkbox"
            :checked="settings.copy_files_on_import"
            @change="updateSettings({ copy_files_on_import: ($event.target as HTMLInputElement).checked })"
          />
          {{ $t("settings.importing.copy") }}
        </label>
        <p class="settings-subtitle">{{ $t("settings.importing.copyHelp") }}</p>
      </section>
      <section class="settings-card">
        <h3>{{ $t("settings.importing.formatsTitle") }}</h3>
        <p class="settings-subtitle">{{ $t("settings.importing.formats") }}</p>
      </section>
    </div>

    <div v-else-if="tab === 'viewer'" class="settings-grid">
      <section class="settings-card">
        <h3>{{ $t("settings.viewer.grid") }}</h3>
        <label class="option">
          <input
            type="checkbox"
            :checked="settings.square_thumbnails"
            @change="updateSettings({ square_thumbnails: ($event.target as HTMLInputElement).checked })"
          />
          {{ $t("settings.viewer.square") }}
        </label>
        <label class="option">
          <input
            type="checkbox"
            :checked="settings.newest_first"
            @change="updateSettings({ newest_first: ($event.target as HTMLInputElement).checked })"
          />
          {{ $t("settings.viewer.newestFirst") }}
        </label>
        <label class="settings-field">
          <span>{{ $t("settings.viewer.thumbnailSize") }}</span>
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
        <h3>{{ $t("settings.viewer.videos") }}</h3>
        <label class="option">
          <input
            type="checkbox"
            :checked="settings.autoplay_videos"
            @change="updateSettings({ autoplay_videos: ($event.target as HTMLInputElement).checked })"
          />
          {{ $t("settings.viewer.autoplay") }}
        </label>
      </section>
    </div>

    <div v-else class="settings-grid">
      <section class="settings-card">
        <h3>{{ $t("settings.advanced.thumbnails") }}</h3>
        <p class="settings-subtitle">{{ $t("settings.advanced.thumbnailsText") }}</p>
        <button class="ghost" :disabled="busy" @click="rebuild">{{ $t("settings.advanced.rebuild") }}</button>
      </section>
      <section class="settings-card">
        <h3>{{ $t("settings.advanced.places") }}</h3>
        <p class="settings-subtitle">{{ $t("settings.advanced.placesText") }}</p>
        <button class="ghost" :disabled="busy" @click="findPlaces">{{ $t("settings.advanced.rebuildPlaces") }}</button>
        <p class="settings-subtitle">{{ $t("settings.advanced.attribution") }}</p>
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
