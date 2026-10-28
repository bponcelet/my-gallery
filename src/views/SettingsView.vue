<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import { useRoute } from "vue-router";
import { useI18n } from "vue-i18n";
import { ask, open } from "@tauri-apps/plugin-dialog";
import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
import { api, type ModelInfo, type TargetStatus } from "../api";
import { family, refreshFamily } from "../stores/family";
import { promptText, rebuildThumbnails } from "../composables/useActions";
import { formatDate, formatFileSize } from "../format";
import { LOCALES } from "../i18n";
import { refreshStorage, summary, syncStatus, targets } from "../stores/storage";
import {
  aiModels,
  analysisStatus,
  analysisTaskName,
  cancelModelDownload,
  deleteModel,
  downloadFeatureModels,
  downloadModel,
  featureModels,
  modelProgress,
  refreshModels,
} from "../stores/analysis";
import { libraryPath, mergeLibrary, moveLibrary, notifyLibraryChanged, requireLibraryPath } from "../stores/library";
import { MAX_TILE_SIZE, MIN_TILE_SIZE, settings, updateSettings } from "../stores/settings";

type Tab = "general" | "storage" | "family" | "import" | "viewer" | "analysis" | "advanced";
const tabs: Tab[] = ["general", "storage", "family", "import", "viewer", "analysis", "advanced"];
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

// --- Background analysis and models ----------------------------------------------

const analysisLine = computed(() => {
  const s = analysisStatus.value;
  if (!s) return "";
  if (s.state === "running" && s.task) return `${analysisTaskName(s.task)} ${s.done}/${s.total}`;
  const waiting = s.pending > 0 ? t("settings.analysis.waiting", s.pending) : "";
  if (s.state === "paused") return [t("settings.analysis.paused"), waiting].filter(Boolean).join(" · ");
  if (s.state === "on_battery") return [t("settings.analysis.onBattery"), waiting].filter(Boolean).join(" · ");
  if (waiting) return waiting;
  const lastRun = s.last_run_at ? ` · ${t("settings.analysis.lastRun", { date: formatDate(s.last_run_at) })}` : "";
  return `${t("settings.analysis.upToDate")}${lastRun}`;
});

async function analyzeNow() {
  await api.analyzeNow();
}

const searchModels = featureModels("search");
const faceModels = featureModels("faces");

async function setPeople(enabled: boolean) {
  await updateSettings({ people: enabled });
  if (!enabled) return;
  try {
    await downloadFeatureModels("faces");
    status.value = t("settings.analysis.peopleReady");
  } catch (error) {
    status.value = t("settings.analysis.downloadFailed", { name: t("settings.analysis.peopleTitle"), error: String(error) });
  }
}

const faceModelsLine = computed(() => {
  const state = faceModels.value;
  if (state.models.length === 0) return "";
  if (state.downloading) {
    return t("settings.analysis.downloading", { done: formatFileSize(state.done), total: formatFileSize(state.total) });
  }
  if (state.installed) return t("settings.analysis.modelsReady");
  return t("settings.analysis.modelsNeeded", { size: formatFileSize(state.total) });
});

async function deleteFaceData() {
  const confirmed = await ask(t("settings.analysis.deleteFacesConfirm"), {
    title: t("settings.analysis.deleteFaces"),
    kind: "warning",
    okLabel: t("common.delete"),
    cancelLabel: t("common.cancel"),
  });
  if (!confirmed) return;
  await withStatus(t("settings.analysis.deletingFaces"), async () => {
    settings.value = await api.deleteFaceData(requireLibraryPath());
    return t("settings.analysis.facesDeleted");
  });
}

async function setContentSearch(enabled: boolean) {
  await updateSettings({ content_search: enabled });
  if (enabled) await downloadSearchModels();
}

async function downloadSearchModels() {
  try {
    await downloadFeatureModels("search");
    status.value = t("settings.analysis.contentReady");
  } catch (error) {
    status.value = t("settings.analysis.downloadFailed", { name: t("settings.analysis.contentTitle"), error: String(error) });
  }
}

const searchModelsLine = computed(() => {
  const state = searchModels.value;
  if (state.models.length === 0) return "";
  if (state.downloading) {
    return t("settings.analysis.downloading", {
      done: formatFileSize(state.done),
      total: formatFileSize(state.total),
    });
  }
  if (state.installed) return t("settings.analysis.modelsReady");
  return t("settings.analysis.modelsNeeded", { size: formatFileSize(state.total) });
});

async function download(model: ModelInfo) {
  try {
    await downloadModel(model.id);
  } catch (error) {
    status.value = t("settings.analysis.downloadFailed", { name: model.name, error: String(error) });
  }
}

async function removeModel(model: ModelInfo) {
  const confirmed = await ask(t("settings.analysis.deleteConfirm", { name: model.name }), {
    title: t("settings.analysis.modelsTitle"),
    kind: "warning",
    okLabel: t("common.delete"),
    cancelLabel: t("common.cancel"),
  });
  if (confirmed) await deleteModel(model.id);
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

// --- Space on this computer --------------------------------------------------

const SPACE_OPTIONS = [0, 10, 25, 50, 100, 250, 500, 1000, 2000];
const spaceOptions = computed(() =>
  SPACE_OPTIONS.includes(settings.value.local_originals_gb)
    ? SPACE_OPTIONS
    : [...SPACE_OPTIONS, settings.value.local_originals_gb].sort((a, b) => a - b)
);

function spaceLabel(gb: number) {
  if (gb === 0) return t("settings.space.unlimited");
  return gb >= 1000 ? t("settings.space.tb", { n: gb / 1000 }) : t("settings.space.gb", { n: gb });
}

async function setSpace(gb: number) {
  await updateSettings({ local_originals_gb: gb });
  await api.syncNow();
}

// --- Family library -----------------------------------------------------------

const memberName = ref("");
const familyName = ref("");

const familyLine = computed(() => {
  const status = family.value;
  if (!status?.joined) return "";
  return [
    status.waiting > 0 ? t("settings.family.waiting", status.waiting) : t("settings.family.allShared"),
    status.last_exchange_at ? t("settings.family.lastExchange", { date: formatDate(status.last_exchange_at) }) : "",
  ]
    .filter(Boolean)
    .join(" · ");
});

async function joinFamily() {
  const folder = await open({ directory: true, multiple: false, title: t("settings.family.pickFolder") });
  if (!folder || Array.isArray(folder)) return;
  const existing = await api.familyInFolder(folder);
  const name = existing ?? (familyName.value.trim() || t("settings.family.defaultName"));
  const confirmed = await ask(
    existing ? t("settings.family.joinConfirm", { name }) : t("settings.family.createConfirm", { name }),
    { title: t("settings.family.title"), kind: "info", okLabel: t("settings.family.join"), cancelLabel: t("common.cancel") }
  );
  if (!confirmed) return;
  await withStatus(t("settings.family.joining"), async () => {
    family.value = await api.joinFamily(requireLibraryPath(), folder, memberName.value, name);
    await refreshStorage();
    return t("settings.family.joined", { name: family.value.name ?? name });
  });
}

async function leaveFamily() {
  const name = family.value?.name ?? "";
  const confirmed = await ask(t("settings.family.leaveConfirm", { name }), {
    title: t("settings.family.leaveTitle"),
    kind: "warning",
    okLabel: t("settings.family.leaveTitle"),
    cancelLabel: t("common.cancel"),
  });
  if (!confirmed) return;
  await withStatus(t("settings.family.leaving"), async () => {
    const removed = await api.leaveFamily(requireLibraryPath());
    await Promise.all([refreshFamily(), refreshStorage(), notifyLibraryChanged()]);
    return t("settings.family.left", removed);
  });
}

onMounted(() => {
  void refreshStorage();
  void refreshFamily();
  void refreshModels();
});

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
          <!-- The family folder is left from the Family tab. -->
          <button v-if="target.kind !== 'family'" class="ghost" @click="removeTarget(target)">{{ $t("common.remove") }}</button>
        </div>
      </section>

      <section class="settings-card">
        <h3>{{ $t("settings.space.title") }}</h3>
        <label class="settings-field">
          <span>{{ $t("settings.space.label") }}</span>
          <select
            class="detail-select"
            :value="settings.local_originals_gb"
            @change="setSpace(Number(($event.target as HTMLSelectElement).value))"
          >
            <option v-for="gb in spaceOptions" :key="gb" :value="gb">{{ spaceLabel(gb) }}</option>
          </select>
        </label>
        <p class="settings-subtitle">{{ $t("settings.space.help") }}</p>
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

    <div v-else-if="tab === 'family'" class="settings-grid">
      <template v-if="family?.joined">
        <section class="settings-card wide">
          <h3>
            {{ family.name }}
            <span class="storage-badge" :class="family.online ? 'online' : 'offline'">
              {{ family.online ? $t("settings.storage.online") : $t("settings.storage.offline") }}
            </span>
          </h3>
          <div class="settings-path">{{ family.folder }}</div>
          <p class="settings-subtitle">{{ familyLine }}</p>
          <p v-if="!family.online && family.offline_reason" class="storage-error">{{ family.offline_reason }}</p>
          <div class="detail-actions">
            <button class="primary" @click="syncNow">{{ $t("settings.family.exchangeNow") }}</button>
            <button class="ghost" :disabled="busy" @click="leaveFamily">{{ $t("settings.family.leave") }}</button>
          </div>
        </section>
        <section class="settings-card">
          <h3>{{ $t("settings.family.members") }}</h3>
          <div v-for="member in family.members" :key="member.id" class="family-member">
            <strong>{{ member.is_me ? $t("nav.familyMe", { name: member.name }) : member.name }}</strong>
            <span>{{ $t("settings.family.items", member.items) }}</span>
          </div>
        </section>
      </template>
      <section v-else class="settings-card wide">
        <h3>{{ $t("settings.family.title") }}</h3>
        <p class="settings-subtitle">{{ $t("settings.family.text") }}</p>
        <label class="settings-field">
          <span>{{ $t("settings.family.yourName") }}</span>
          <input v-model="memberName" class="detail-select" />
        </label>
        <label class="settings-field">
          <span>{{ $t("settings.family.familyName") }}</span>
          <input v-model="familyName" class="detail-select" :placeholder="$t('settings.family.defaultName')" />
        </label>
        <button class="primary" :disabled="busy || !memberName.trim()" @click="joinFamily">
          {{ $t("settings.family.chooseFolder") }}
        </button>
        <p class="settings-subtitle">{{ $t("settings.family.folderHelp") }}</p>
      </section>
      <section class="settings-card">
        <h3>{{ $t("settings.family.whatTitle") }}</h3>
        <p class="settings-subtitle">{{ $t("settings.family.shared") }}</p>
        <p class="settings-subtitle">{{ $t("settings.family.personal") }}</p>
        <p class="settings-subtitle">{{ $t("settings.family.hiddenNote") }}</p>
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

    <div v-else-if="tab === 'analysis'" class="settings-grid">
      <section class="settings-card wide">
        <h3>{{ $t("settings.analysis.title") }}</h3>
        <p class="settings-subtitle">{{ $t("settings.analysis.text") }}</p>
        <p v-if="analysisLine" class="settings-path">{{ analysisLine }}</p>
        <progress
          v-if="analysisStatus?.state === 'running' && analysisStatus.total > 1"
          :value="analysisStatus.done"
          :max="analysisStatus.total"
        ></progress>
        <p v-if="analysisStatus?.last_error" class="storage-error">{{ analysisStatus.last_error }}</p>
        <label class="option">
          <input
            type="checkbox"
            :checked="settings.analyze_on_battery"
            @change="updateSettings({ analyze_on_battery: ($event.target as HTMLInputElement).checked })"
          />
          {{ $t("settings.analysis.onBatteryOption") }}
        </label>
        <div class="detail-actions">
          <button class="ghost" @click="updateSettings({ analysis_paused: !settings.analysis_paused })">
            {{ settings.analysis_paused ? $t("common.resume") : $t("common.pause") }}
          </button>
          <button class="ghost" :disabled="settings.analysis_paused" @click="analyzeNow">
            {{ $t("settings.analysis.analyzeNow") }}
          </button>
        </div>
      </section>
      <section class="settings-card">
        <h3>{{ $t("settings.analysis.contentTitle") }}</h3>
        <p class="settings-subtitle">{{ $t("settings.analysis.contentText") }}</p>
        <label class="option">
          <input
            type="checkbox"
            :checked="settings.content_search"
            :disabled="searchModels.downloading"
            @change="setContentSearch(($event.target as HTMLInputElement).checked)"
          />
          {{ $t("settings.analysis.contentOption") }}
        </label>
        <p v-if="searchModelsLine" class="settings-subtitle">{{ searchModelsLine }}</p>
        <progress v-if="searchModels.downloading" :value="searchModels.done" :max="Math.max(1, searchModels.total)"></progress>
        <button
          v-if="settings.content_search && !searchModels.installed && !searchModels.downloading"
          class="ghost"
          @click="downloadSearchModels"
        >
          {{ $t("settings.analysis.downloadModels") }}
        </button>
      </section>
      <section class="settings-card">
        <h3>{{ $t("settings.analysis.peopleTitle") }}</h3>
        <p class="settings-subtitle">{{ $t("settings.analysis.peopleText") }}</p>
        <p class="settings-subtitle">{{ $t("settings.analysis.peoplePrivacy") }}</p>
        <label class="option">
          <input
            type="checkbox"
            :checked="settings.people"
            :disabled="faceModels.downloading"
            @change="setPeople(($event.target as HTMLInputElement).checked)"
          />
          {{ $t("settings.analysis.peopleOption") }}
        </label>
        <p v-if="settings.people && faceModelsLine" class="settings-subtitle">{{ faceModelsLine }}</p>
        <progress v-if="faceModels.downloading" :value="faceModels.done" :max="Math.max(1, faceModels.total)"></progress>
        <div class="detail-actions">
          <button
            v-if="settings.people && !faceModels.installed && !faceModels.downloading"
            class="ghost"
            @click="setPeople(true)"
          >
            {{ $t("settings.analysis.downloadModels") }}
          </button>
          <button class="ghost" :disabled="busy" @click="deleteFaceData">{{ $t("settings.analysis.deleteFaces") }}</button>
        </div>
      </section>
      <section class="settings-card">
        <h3>{{ $t("settings.analysis.placesTitle") }}</h3>
        <p class="settings-subtitle">{{ $t("settings.analysis.placesText") }}</p>
        <p class="settings-subtitle">{{ $t("settings.analysis.attribution") }}</p>
      </section>
      <section class="settings-card">
        <h3>{{ $t("settings.analysis.modelsTitle") }}</h3>
        <p class="settings-subtitle">{{ $t("settings.analysis.modelsText") }}</p>
        <p v-if="aiModels.length === 0" class="settings-subtitle">{{ $t("settings.analysis.noModels") }}</p>
        <div v-for="model in aiModels" :key="model.id" class="model-row">
          <div class="model-name">
            {{ model.name }}
            <span class="model-meta">
              {{ formatFileSize(model.size) }} ·
              <a href="#" @click.prevent="openUrl(model.license_url)">{{ $t("settings.analysis.license", { license: model.license }) }}</a>
            </span>
          </div>
          <progress
            v-if="model.downloading"
            :value="modelProgress[model.id]?.done ?? 0"
            :max="Math.max(1, model.size)"
          ></progress>
          <div class="detail-actions">
            <template v-if="model.downloading">
              <button class="ghost" @click="cancelModelDownload(model.id)">{{ $t("common.cancel") }}</button>
            </template>
            <template v-else-if="model.installed">
              <span class="storage-badge online">{{ $t("settings.analysis.installed") }}</span>
              <button class="ghost" @click="removeModel(model)">{{ $t("common.delete") }}</button>
            </template>
            <button v-else class="ghost" @click="download(model)">{{ $t("settings.analysis.download") }}</button>
          </div>
        </div>
      </section>
    </div>

    <div v-else class="settings-grid">
      <section class="settings-card">
        <h3>{{ $t("settings.advanced.thumbnails") }}</h3>
        <p class="settings-subtitle">{{ $t("settings.advanced.thumbnailsText") }}</p>
        <button class="ghost" :disabled="busy" @click="rebuild">{{ $t("settings.advanced.rebuild") }}</button>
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

.family-member {
  display: flex;
  justify-content: space-between;
  gap: 12px;
  padding: 6px 0;
  font-size: 13px;
  color: #4b5563;
}

.family-member strong {
  color: #111827;
  font-weight: 600;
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

.model-row {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding-top: 8px;
  border-top: 1px solid #e5e7eb;
}

.model-name {
  font-size: 13px;
  font-weight: 600;
}

.model-meta {
  display: block;
  font-weight: 400;
  color: #6b7280;
}

.settings-field {
  display: flex;
  flex-direction: column;
  gap: 6px;
  font-size: 13px;
  color: #4b5563;
}
</style>
