<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useRoute, useRouter } from "vue-router";
import VirtualGrid, { type GridSection } from "../components/VirtualGrid.vue";
import TimelineCards from "../components/TimelineCards.vue";
import {
  api,
  queryKey,
  type AssetQuery,
  type AssetScope,
  type AssetTile,
  type MediaFilter,
  type TimelineGroup,
} from "../api";
import { useAssetFeed } from "../composables/useAssetFeed";
import { useGridSelection } from "../composables/useGridSelection";
import { useImport } from "../composables/useImport";
import {
  deleteAlbum,
  deleteAssets,
  emptyRecentlyDeleted,
  openAdjustDate,
  openAlbumPicker,
  openExport,
  removeFromAlbum,
  renameAlbum,
  restoreAssets,
  revealInFolder,
  rotate,
  setHidden,
  setOffload,
  toggleFavorite,
} from "../composables/useActions";
import { formatDate, formatGroupLabel } from "../format";
import { albums, libraryPath, libraryVersion } from "../stores/library";
import { browseQuery, browseReturnPath } from "../stores/selection";
import { MAX_TILE_SIZE, MIN_TILE_SIZE, settings, updateSettings } from "../stores/settings";
import { libraryMode, selectAllRequests, type LibraryMode as ViewMode } from "../stores/view";

type ScopeKind = AssetScope["kind"];

const route = useRoute();
const router = useRouter();
const { openImportDialog } = useImport();

const scopeKind = computed(() => (route.meta.scope as ScopeKind | undefined) ?? "library");
const routeId = computed(() => Number(route.params.id));

const scope = computed<AssetScope | null>(() => {
  switch (scopeKind.value) {
    case "album":
      return Number.isNaN(routeId.value) ? null : { kind: "album", album_id: routeId.value };
    case "import":
      return Number.isNaN(routeId.value) ? null : { kind: "import", import_id: routeId.value };
    default:
      return { kind: scopeKind.value } as AssetScope;
  }
});

const album = computed(() =>
  scopeKind.value === "album" ? albums.value.find((item) => item.id === routeId.value) : undefined
);
const importLabel = ref("");
const title = computed(() => {
  if (scopeKind.value === "album") return album.value?.name ?? "Album";
  if (scopeKind.value === "import") return importLabel.value || "Import";
  return (route.meta.title as string | undefined) ?? "Library";
});

const isTimeline = computed(() => scopeKind.value === "library");
const isDeleted = computed(() => scopeKind.value === "deleted");
const isHidden = computed(() => scopeKind.value === "hidden");

// --- Query ------------------------------------------------------------------

const searchInput = ref("");
const search = ref("");
let searchTimer = 0;
watch(searchInput, (value) => {
  window.clearTimeout(searchTimer);
  searchTimer = window.setTimeout(() => (search.value = value.trim()), 250);
});
const filter = ref<MediaFilter>("all");
/** Library mode is shared with the View menu; other scopes always show the grid. */
const mode = computed<ViewMode>({
  get: () => (isTimeline.value ? libraryMode.value : "all"),
  set: (value) => {
    libraryMode.value = value;
  },
});

const query = computed<AssetQuery | null>(() =>
  scope.value
    ? {
        scope: scope.value,
        filter: filter.value,
        search: search.value || null,
        newest_first: settings.value.newest_first,
      }
    : null
);

/** Search results and non-library scopes always show the photo grid. */
const effectiveMode = computed<ViewMode>(() =>
  isTimeline.value && !search.value ? mode.value : "all"
);
const showCards = computed(() => effectiveMode.value === "years" || effectiveMode.value === "months");

const feed = useAssetFeed(
  () => (showCards.value ? null : query.value),
  () => (effectiveMode.value === "days" ? "day" : null)
);
const sections = computed<GridSection[]>(() =>
  effectiveMode.value === "days"
    ? feed.groups.value.map((group) => ({
        start: group.start_index,
        count: group.count,
        label: formatGroupLabel(group.key, "day"),
      }))
    : []
);

const cardGroups = ref<TimelineGroup[]>([]);
const cardFocusKey = ref<string | null>(null);
async function loadCards() {
  if (!showCards.value || !query.value || !libraryPath.value) return;
  cardGroups.value = await api.getTimeline(
    libraryPath.value,
    query.value,
    effectiveMode.value === "years" ? "year" : "month",
    true
  );
}
watch([showCards, effectiveMode, () => (query.value ? queryKey(query.value) : ""), libraryVersion], loadCards, {
  immediate: true,
});

/** Index the grid scrolls to when it appears after picking a month. */
const gridInitialIndex = ref<number | null>(null);
function onCardSelect(group: TimelineGroup) {
  if (effectiveMode.value === "years") {
    cardFocusKey.value = group.key;
    mode.value = "months";
  } else {
    gridInitialIndex.value = group.start_index;
    mode.value = "days";
  }
}
function setMode(next: ViewMode) {
  gridInitialIndex.value = null;
  cardFocusKey.value = null;
  mode.value = next;
}

// --- Selection and actions ------------------------------------------------------

const {
  selectedIds,
  selectionCount,
  focusIndex,
  onTileClick,
  selectIndex,
  selectAll,
  selectForContextMenu,
  clearSelection,
  selectedIdList,
} = useGridSelection(feed);

watch(() => (query.value ? queryKey(query.value) : ""), clearSelection);
watch(selectAllRequests, () => {
  if (!showCards.value) selectAll();
});

const contextMenu = ref({ visible: false, x: 0, y: 0 });

async function openAsset(id: number) {
  if (!query.value) return;
  browseQuery.value = { ...query.value };
  browseReturnPath.value = route.fullPath;
  await router.push({ name: "detail", params: { id } });
}

function onTileOpen(_index: number, tile: AssetTile) {
  openAsset(tile.id);
}

async function onActivate(index: number) {
  const tile = feed.tileAt(index);
  const id = tile?.id ?? (await feed.idsInRange(index, index))[0];
  if (id !== undefined) openAsset(id);
}

function onContextMenu(event: MouseEvent, index: number, tile: AssetTile) {
  selectForContextMenu(index, tile);
  contextMenu.value = {
    visible: true,
    x: Math.min(event.clientX, window.innerWidth - 240),
    y: Math.min(event.clientY, window.innerHeight - 420),
  };
}

function closeContextMenu() {
  contextMenu.value.visible = false;
}

/** Runs an action on the selection and closes the context menu. */
async function run(action: (ids: number[]) => unknown, clear = false) {
  closeContextMenu();
  const ids = selectedIdList();
  if (ids.length === 0) return;
  await action(ids);
  if (clear) clearSelection();
}

function deleteSelection() {
  if (isDeleted.value) return;
  run(deleteAssets, true);
}

async function onDeleteAlbum() {
  if (album.value && (await deleteAlbum(album.value))) {
    await router.replace("/library");
  }
}

function onKeydown(event: KeyboardEvent) {
  const target = event.target as HTMLElement | null;
  if (target && ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName)) return;
  if (event.key === "." && !isDeleted.value) {
    run(toggleFavorite);
  }
}

const zoomInput = ref(settings.value.tile_size);
watch(() => settings.value.tile_size, (value) => (zoomInput.value = value));
let zoomTimer = 0;
function onZoom() {
  window.clearTimeout(zoomTimer);
  zoomTimer = window.setTimeout(() => updateSettings({ tile_size: zoomInput.value }), 200);
}

async function loadImportLabel() {
  if (scopeKind.value !== "import" || !libraryPath.value) return;
  const sessions = await api.listImports(libraryPath.value);
  const session = sessions.find((item) => item.id === routeId.value);
  importLabel.value = session ? `Import of ${formatDate(session.started_at)}` : "Import";
}
watch([routeId, scopeKind], loadImportLabel, { immediate: true });

const emptyMessage = computed(() => {
  if (search.value) return `No results for “${search.value}”.`;
  switch (scopeKind.value) {
    case "favorites":
      return "No favorites yet. Press . or click ♥ in the viewer to add one.";
    case "hidden":
      return "No hidden items.";
    case "deleted":
      return "Recently Deleted is empty.";
    case "album":
      return "This album is empty. Select photos in the library and choose Add to Album.";
    default:
      return "Nothing to show.";
  }
});

onMounted(() => {
  window.addEventListener("click", closeContextMenu);
  window.addEventListener("keydown", onKeydown);
});

onBeforeUnmount(() => {
  window.removeEventListener("click", closeContextMenu);
  window.removeEventListener("keydown", onKeydown);
});
</script>

<template>
  <div class="library-view grid-view">
    <header class="topbar">
      <div class="topbar-left">
        <div class="breadcrumb">
          {{ title }}
          <span class="breadcrumb-count" v-if="!showCards">
            {{ feed.count.value }} item{{ feed.count.value === 1 ? "" : "s" }}
          </span>
        </div>
        <div v-if="isTimeline && !search" class="view-toggle">
          <button class="pill" :class="{ active: mode === 'years' }" @click="setMode('years')">Years</button>
          <button class="pill" :class="{ active: mode === 'months' }" @click="setMode('months')">Months</button>
          <button class="pill" :class="{ active: mode === 'days' }" @click="setMode('days')">Days</button>
          <button class="pill" :class="{ active: mode === 'all' }" @click="setMode('all')">All Photos</button>
        </div>
        <div v-else-if="isDeleted" class="import-subtitle">
          Items are kept for {{ settings.deleted_retention_days }} days before being removed.
        </div>
      </div>
      <div class="topbar-center">
        <div class="search">
          <span class="search-icon"></span>
          <input
            v-model="searchInput"
            type="search"
            data-search
            placeholder="Search names, titles, keywords, cameras, dates"
            @keydown.escape="searchInput = ''"
          />
        </div>
      </div>
      <div class="topbar-right">
        <template v-if="album">
          <button class="ghost" @click="renameAlbum(album)">Rename</button>
          <button class="ghost" @click="onDeleteAlbum">Delete Album</button>
        </template>
        <button v-if="isDeleted" class="primary" :disabled="feed.count.value === 0" @click="emptyRecentlyDeleted">
          Empty Recently Deleted
        </button>
        <button v-else class="primary" @click="openImportDialog">Import</button>
      </div>
    </header>

    <div class="library-toolbar">
      <div class="toolbar-left">
        <template v-if="selectionCount > 0">
          <div class="select"><span>{{ selectionCount }} selected</span></div>
          <template v-if="isDeleted">
            <button class="ghost" @click="run(restoreAssets, true)">Restore</button>
          </template>
          <template v-else>
            <button class="ghost icon" title="Favorite (.)" @click="run(toggleFavorite)">♥</button>
            <button class="ghost icon" title="Rotate Counterclockwise" @click="run((ids) => rotate(ids, -1))">⟲</button>
            <button class="ghost icon" title="Rotate Clockwise" @click="run((ids) => rotate(ids, 1))">⟳</button>
            <button class="ghost" @click="run(openAlbumPicker)">Add to Album</button>
            <button class="ghost" @click="run((ids) => openExport(ids))">Export</button>
            <button v-if="isHidden" class="ghost" @click="run((ids) => setHidden(ids, false), true)">Unhide</button>
            <button v-if="album" class="ghost" @click="run((ids) => removeFromAlbum(album!.id, ids), true)">
              Remove from Album
            </button>
            <button class="ghost" @click="deleteSelection">Delete</button>
          </template>
        </template>
      </div>
      <div class="toolbar-right">
        <label class="zoom" title="Thumbnail size">
          <span>−</span>
          <input
            v-model.number="zoomInput"
            type="range"
            :min="MIN_TILE_SIZE"
            :max="MAX_TILE_SIZE"
            step="10"
            @input="onZoom"
          />
          <span>+</span>
        </label>
        <select v-model="filter" class="detail-select" title="Filter">
          <option value="all">Filter By: All Items</option>
          <option value="favorites">Favorites</option>
          <option value="photos">Photos</option>
          <option value="videos">Videos</option>
          <option value="offloaded">Offloaded</option>
          <option value="not_backed_up">Not Backed Up</option>
        </select>
        <select
          v-if="!isDeleted"
          class="detail-select"
          :value="settings.newest_first ? 'desc' : 'asc'"
          title="Sort"
          @change="updateSettings({ newest_first: ($event.target as HTMLSelectElement).value === 'desc' })"
        >
          <option value="asc">Oldest First</option>
          <option value="desc">Newest First</option>
        </select>
      </div>
    </div>

    <TimelineCards
      v-if="showCards"
      :groups="cardGroups"
      :granularity="effectiveMode === 'years' ? 'year' : 'month'"
      :focus-key="cardFocusKey"
      @select="onCardSelect"
    />
    <div v-else-if="feed.isLoaded.value && feed.count.value === 0" class="photos-empty">
      {{ emptyMessage }}
    </div>
    <VirtualGrid
      v-else
      :key="`${effectiveMode}:${route.fullPath}`"
      :count="feed.count.value"
      :tile-at="feed.tileAt"
      :selected-ids="selectedIds"
      :sections="sections"
      :tile-size="settings.tile_size"
      :square="settings.square_thumbnails"
      :focus-index="focusIndex"
      :initial-index="gridInitialIndex"
      :scroll-key="`${route.fullPath}:${effectiveMode}:${search}`"
      @range="feed.ensureRange"
      @tile-click="onTileClick"
      @tile-open="onTileOpen"
      @tile-contextmenu="onContextMenu"
      @navigate="selectIndex"
      @activate="onActivate"
      @delete-selection="deleteSelection"
      @select-all="selectAll"
    />

    <div
      v-if="contextMenu.visible"
      class="context-menu"
      :style="{ top: `${contextMenu.y}px`, left: `${contextMenu.x}px` }"
      @click.stop
    >
      <template v-if="isDeleted">
        <button class="context-item neutral" @click="run(restoreAssets, true)">Restore</button>
      </template>
      <template v-else>
        <button class="context-item neutral" @click="run((ids) => openAsset(ids[0]))">Open</button>
        <button class="context-item neutral" @click="run(toggleFavorite)">Favorite / Unfavorite</button>
        <button class="context-item neutral" @click="run((ids) => rotate(ids, 1))">Rotate Clockwise</button>
        <button class="context-item neutral" @click="run((ids) => rotate(ids, -1))">Rotate Counterclockwise</button>
        <div class="context-separator"></div>
        <button class="context-item neutral" @click="run(openAlbumPicker)">Add to Album…</button>
        <button v-if="album" class="context-item neutral" @click="run((ids) => removeFromAlbum(album!.id, ids), true)">
          Remove from Album
        </button>
        <button class="context-item neutral" @click="run(openAdjustDate)">Adjust Date and Time…</button>
        <div class="context-separator"></div>
        <button class="context-item neutral" @click="run((ids) => openExport(ids))">Export…</button>
        <button class="context-item neutral" @click="run((ids) => openExport(ids, true))">Export Unmodified Original…</button>
        <button class="context-item neutral" @click="run((ids) => revealInFolder(ids[0]))">Show in File Manager</button>
        <div class="context-separator"></div>
        <button class="context-item neutral" @click="run((ids) => setOffload(ids, true))">Offload Original</button>
        <button class="context-item neutral" @click="run((ids) => setOffload(ids, false))">Keep Original on This Computer</button>
        <div class="context-separator"></div>
        <button v-if="isHidden" class="context-item neutral" @click="run((ids) => setHidden(ids, false), true)">Unhide</button>
        <button v-else class="context-item neutral" @click="run((ids) => setHidden(ids, true), true)">Hide</button>
        <button class="context-item" @click="deleteSelection">Delete</button>
      </template>
    </div>
  </div>
</template>

<style scoped>
.breadcrumb-count {
  margin-left: 8px;
  font-weight: 500;
  font-size: 13px;
  color: #6b7280;
}

.zoom {
  display: flex;
  align-items: center;
  gap: 6px;
  color: #6b7280;
  font-size: 14px;
}

.zoom input {
  width: 120px;
}

.ghost.icon {
  padding: 8px 11px;
  font-size: 15px;
  line-height: 1;
}

.photos-empty {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  color: #6b7280;
  font-size: 15px;
}
</style>
