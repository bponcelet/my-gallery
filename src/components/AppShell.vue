<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useRoute, useRouter } from "vue-router";
import { useI18n } from "vue-i18n";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import type { UnlistenFn } from "@tauri-apps/api/event";
import AppDialogs from "./AppDialogs.vue";
import { api, fileSrc, type AlbumSummary } from "../api";
import { createAlbum, deleteAlbum, renameAlbum, showNotice } from "../composables/useActions";
import { useImport } from "../composables/useImport";
import { setupMenu } from "../composables/useMenu";
import { processPendingThumbnails } from "../composables/useThumbnailer";
import {
  albums,
  initLibrary,
  isLibraryEmpty,
  libraryPath,
  libraryVersion,
  notifyLibraryChanged,
  requireLibraryPath,
} from "../stores/library";
import { selectedIds } from "../stores/selection";
import { loadSettings, settings } from "../stores/settings";
import { startRoute } from "../stores/view";
import { activityLabel, refreshStorage, syncStatus, watchSync } from "../stores/storage";
import { family, refreshFamily } from "../stores/family";
import { analysisLabel, analysisStatus, watchAnalysis } from "../stores/analysis";
import { refreshImportJobs, watchImportJobs } from "../stores/importJobs";
import ImportJobsPanel from "./ImportJobsPanel.vue";

const route = useRoute();
const router = useRouter();
const { t, locale } = useI18n();
const { openImportDialog, scanSources } = useImport();

const isDragging = ref(false);
const albumMenu = ref<{ album: AlbumSummary; x: number; y: number } | null>(null);
let unlistenDragDrop: UnlistenFn | null = null;

const navigation = computed(() => [
  {
    label: t("nav.sectionLibrary"),
    items: [
      { label: t("nav.photos"), to: "/library" },
      { label: t("nav.events"), to: "/events" },
      { label: t("nav.map"), to: "/map" },
      { label: t("nav.favorites"), to: "/favorites" },
      ...(settings.value.people ? [{ label: t("nav.people"), to: "/people" }] : []),
      { label: t("nav.imports"), to: "/imports" },
    ],
  },
  ...(family.value?.joined
    ? [
        {
          label: family.value.name ?? t("nav.sectionFamily"),
          items: family.value.members.map((member) => ({
            label: member.is_me ? t("nav.familyMe", { name: member.name }) : member.name,
            to: `/member/${member.id}`,
          })),
        },
      ]
    : []),
  {
    label: t("nav.sectionMediaTypes"),
    items: [
      { label: t("nav.videos"), to: "/videos" },
      { label: t("nav.raw"), to: "/raw" },
    ],
  },
  {
    label: t("nav.sectionUtilities"),
    items: [
      { label: t("nav.duplicates"), to: "/duplicates" },
      { label: t("nav.hidden"), to: "/hidden" },
      { label: t("nav.recentlyDeleted"), to: "/deleted" },
    ],
  },
]);

function isActive(path: string) {
  // Pages inside a section (a person, an event) keep it highlighted.
  return route.path === path || route.path.startsWith(`${path}/`) || (path === "/library" && route.path === "/empty");
}

async function newAlbum() {
  const album = await createAlbum();
  if (album) await router.push(`/album/${album.id}`);
}

function openAlbumMenu(event: MouseEvent, album: AlbumSummary) {
  albumMenu.value = { album, x: event.clientX, y: event.clientY };
}

async function onDeleteAlbum(album: AlbumSummary) {
  albumMenu.value = null;
  if ((await deleteAlbum(album)) && route.path === `/album/${album.id}`) {
    await router.replace("/library");
  }
}

/** Copies the selected photo as PNG (the format webview clipboards accept). */
async function copyPhoto() {
  const id = selectedIds.value[0];
  if (id === undefined) return;
  const asset = await api.getAsset(requireLibraryPath(), id);
  if (!asset || asset.media_type !== "image") return;
  try {
    const image = new Image();
    image.crossOrigin = "anonymous";
    image.src = fileSrc(asset.display_path);
    await image.decode();
    const canvas = document.createElement("canvas");
    canvas.width = image.naturalWidth;
    canvas.height = image.naturalHeight;
    canvas.getContext("2d")?.drawImage(image, 0, 0);
    const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/png"));
    if (!blob) throw new Error("Encoding failed");
    await navigator.clipboard.write([new ClipboardItem({ "image/png": blob })]);
    showNotice(t("actions.photoCopied"));
  } catch (error) {
    showNotice(t("actions.copyFailed", { error: String(error) }));
  }
}

async function pastePhoto() {
  try {
    for (const item of await navigator.clipboard.read()) {
      const imageType = item.types.find((type) => type.startsWith("image/"));
      if (!imageType) continue;
      const blob = await item.getType(imageType);
      await api.importClipboardImage(requireLibraryPath(), new Uint8Array(await blob.arrayBuffer()));
      await notifyLibraryChanged();
      showNotice(t("actions.pasted"));
      return;
    }
    showNotice(t("actions.noClipboardImage"));
  } catch (error) {
    showNotice(t("actions.pasteFailed", { error: String(error) }));
  }
}

function closeMenus() {
  albumMenu.value = null;
}

onMounted(async () => {
  window.addEventListener("click", closeMenus);
  const [purged] = await Promise.all([initLibrary(), loadSettings()]);
  if (purged > 0) {
    showNotice(t("actions.purged", purged));
  }
  void watchSync();
  void refreshFamily();
  void watchAnalysis();
  void watchImportJobs();
  if (route.name !== "import" && route.name !== "settings") {
    if (isLibraryEmpty.value) {
      await router.replace("/empty");
    } else if (route.path === "/" || route.path === "/empty" || route.path === "/library") {
      // Startup: reopen the view the app was closed on.
      await router.replace(startRoute());
    }
  }
  await rebuildMenu();
  unlistenDragDrop = await getCurrentWebview().onDragDropEvent((event) => {
    const payload = event.payload;
    if (payload.type === "enter" || payload.type === "over") {
      isDragging.value = true;
    } else if (payload.type === "leave") {
      isDragging.value = false;
    } else if (payload.type === "drop") {
      isDragging.value = false;
      void scanSources(payload.paths);
    }
  });
  void processPendingThumbnails();
});

/** Sidebar activity line: backup runs first, then analysis, then backup state. */
const activity = computed(() => {
  if (syncStatus.value?.running && activityLabel.value) {
    return { label: activityLabel.value, tab: "storage", running: true, title: syncStatus.value.current ?? "" };
  }
  if (analysisLabel.value) {
    return { label: analysisLabel.value, tab: "analysis", running: analysisStatus.value?.state === "running", title: "" };
  }
  if (activityLabel.value) return { label: activityLabel.value, tab: "storage", running: false, title: "" };
  return null;
});

let stopMenu: (() => void) | null = null;

/** (Re)builds the native menu, e.g. after a language change. */
async function rebuildMenu() {
  stopMenu?.();
  stopMenu = await setupMenu(router, { openImportDialog, copyPhoto, pastePhoto }).catch((error) => {
    console.warn("[menu] setup failed", error);
    return null;
  });
}

watch(locale, () => void rebuildMenu());

watch(libraryVersion, () => {
  void processPendingThumbnails();
  void refreshStorage();
});

watch(libraryPath, () => void refreshImportJobs());

onBeforeUnmount(() => {
  window.removeEventListener("click", closeMenus);
  unlistenDragDrop?.();
  stopMenu?.();
});
</script>

<template>
  <div class="app-shell">
    <aside class="sidebar">
      <div v-for="section in navigation" :key="section.label" class="sidebar-section">
        <div class="sidebar-label">{{ section.label }}</div>
        <router-link
          v-for="entry in section.items"
          :key="entry.to"
          :to="entry.to"
          class="sidebar-item"
          :class="{ active: isActive(entry.to) }"
        >
          {{ entry.label }}
        </router-link>
      </div>
      <div class="sidebar-section">
        <div class="sidebar-label">{{ $t("nav.sectionAlbums") }}</div>
        <router-link
          v-for="album in albums"
          :key="album.id"
          :to="`/album/${album.id}`"
          class="sidebar-item"
          :class="{ active: route.path === `/album/${album.id}` }"
          @contextmenu.prevent.stop="openAlbumMenu($event, album)"
        >
          <span class="sidebar-item-name">{{ album.name }}</span>
          <span class="sidebar-count">{{ album.asset_count }}</span>
        </router-link>
        <button class="sidebar-action" @click="newAlbum">{{ $t("nav.newAlbum") }}</button>
      </div>
      <div class="sidebar-footer">
        <ImportJobsPanel />
        <router-link
          v-if="activity"
          :to="`/settings?tab=${activity.tab}`"
          class="sidebar-activity"
          :class="{ running: activity.running }"
          :title="activity.title"
        >
          {{ activity.label }}
        </router-link>
        <button class="sidebar-item" @click="openImportDialog">{{ $t("nav.importEllipsis") }}</button>
        <router-link to="/settings" class="sidebar-item" :class="{ active: isActive('/settings') }">
          {{ $t("nav.settings") }}
        </router-link>
      </div>
    </aside>
    <div class="main">
      <section class="content">
        <slot />
      </section>
    </div>

    <div
      v-if="albumMenu"
      class="context-menu"
      :style="{ top: `${albumMenu.y}px`, left: `${albumMenu.x}px` }"
      @click.stop
    >
      <button class="context-item neutral" @click="renameAlbum(albumMenu.album); albumMenu = null">{{ $t("nav.renameEllipsis") }}</button>
      <button class="context-item" @click="onDeleteAlbum(albumMenu.album)">{{ $t("nav.deleteAlbum") }}</button>
    </div>

    <div v-if="isDragging" class="drop-overlay">
      <div class="drop-card">{{ $t("nav.dropHint") }}</div>
    </div>

    <AppDialogs />
  </div>
</template>

<style scoped>
.app-shell {
  display: grid;
  grid-template-columns: 220px 1fr;
  height: 100vh;
}

.sidebar {
  background: #0f172a;
  color: #e2e8f0;
  padding: 20px 14px;
  display: flex;
  flex-direction: column;
  gap: 22px;
  overflow-y: auto;
}

.sidebar-section {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.sidebar-label {
  font-size: 11px;
  text-transform: uppercase;
  letter-spacing: 0.08em;
  color: #94a3b8;
  padding: 0 10px 6px;
}

.sidebar-item {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 8px;
  color: inherit;
  text-align: left;
  text-decoration: none;
  padding: 7px 10px;
  border-radius: 8px;
  font-size: 14px;
  transition: background 0.15s ease;
}

.sidebar-item:hover {
  background: rgba(148, 163, 184, 0.12);
}

.sidebar-item.active {
  background: rgba(99, 102, 241, 0.3);
  color: #ffffff;
}

.sidebar-item-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.sidebar-count {
  font-size: 11px;
  color: #94a3b8;
}

.sidebar-action {
  text-align: left;
  margin-top: 6px;
  padding: 7px 10px;
  border-radius: 8px;
  color: #c7d2fe;
  background: rgba(99, 102, 241, 0.18);
  font-weight: 600;
  font-size: 12px;
}

.sidebar-action:hover {
  background: rgba(99, 102, 241, 0.28);
}

.sidebar-activity {
  font-size: 11px;
  color: #94a3b8;
  text-decoration: none;
  padding: 4px 10px 8px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.sidebar-activity.running {
  color: #a5b4fc;
}

.sidebar-footer {
  margin-top: auto;
  display: flex;
  flex-direction: column;
  gap: 2px;
  border-top: 1px solid rgba(148, 163, 184, 0.2);
  padding-top: 12px;
}

.main {
  display: flex;
  flex-direction: column;
  height: 100vh;
  min-width: 0;
}

.content {
  flex: 1;
  padding: 24px 28px;
  overflow: auto;
}

.drop-overlay {
  position: fixed;
  inset: 0;
  z-index: 80;
  display: flex;
  align-items: center;
  justify-content: center;
  background: rgba(67, 56, 202, 0.18);
  border: 4px dashed #6366f1;
  pointer-events: none;
}

.drop-card {
  padding: 18px 26px;
  border-radius: 14px;
  background: #ffffff;
  color: #3730a3;
  font-weight: 700;
  box-shadow: 0 16px 32px rgba(15, 23, 42, 0.2);
}

@media (max-width: 820px) {
  .sidebar {
    display: none;
  }

  .app-shell {
    grid-template-columns: 1fr;
  }
}
</style>
