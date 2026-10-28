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
import { openShare } from "../stores/sharing";
import { requireLibraryPath } from "../stores/library";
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
  showNotice,
  toggleFavorite,
} from "../composables/useActions";
import { formatDate, formatGroupLabel } from "../format";
import { t } from "../i18n";
import { albums, libraryPath, libraryVersion } from "../stores/library";
import { editBirthday, namePerson, people, refreshPeople } from "../stores/people";
import {
  eventDates,
  eventPeople,
  eventTitle,
  events,
  mergeWith,
  neighborEvent,
  refreshEvents,
  removeFromEvent,
  renameEvent,
  renameTrip,
  resetEventTitle,
  resetTripTitle,
  splitEventAt,
  trips,
  tripTitle,
} from "../stores/events";
import { browseQuery, browseReturnPath } from "../stores/selection";
import { family } from "../stores/family";
import { mapGroup } from "../stores/mapGroup";
import { MAX_TILE_SIZE, MIN_TILE_SIZE, settings, updateSettings } from "../stores/settings";
import { libraryMode, selectAllRequests, type LibraryMode as ViewMode } from "../stores/view";

/** `map`: the photos of a group picked on the map (see stores/mapGroup). */
type ScopeKind = AssetScope["kind"] | "map";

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
    case "person":
      return Number.isNaN(routeId.value) ? null : { kind: "person", person_id: routeId.value };
    case "event":
      return Number.isNaN(routeId.value) ? null : { kind: "event", event_id: routeId.value };
    case "trip":
      return Number.isNaN(routeId.value) ? null : { kind: "trip", trip_id: routeId.value };
    case "member":
      return Number.isNaN(routeId.value) ? null : { kind: "member", member_id: routeId.value };
    case "map":
      return { kind: "library" };
    default:
      return { kind: scopeKind.value } as AssetScope;
  }
});

const album = computed(() =>
  scopeKind.value === "album" ? albums.value.find((item) => item.id === routeId.value) : undefined
);
const person = computed(() =>
  scopeKind.value === "person" ? people.value.find((item) => item.id === routeId.value) : undefined
);
watch(scopeKind, (kind) => kind === "person" && void refreshPeople(), { immediate: true });
const event = computed(() =>
  scopeKind.value === "event" ? events.value.find((item) => item.id === routeId.value) : undefined
);
watch(scopeKind, (kind) => (kind === "event" || kind === "trip") && void refreshEvents(), { immediate: true });
const trip = computed(() =>
  scopeKind.value === "trip" ? trips.value.find((item) => item.id === routeId.value) : undefined
);
const previousEvent = computed(() => (event.value ? neighborEvent(event.value, "previous") : undefined));
const nextEvent = computed(() => (event.value ? neighborEvent(event.value, "next") : undefined));

async function splitHere(ids: number[]) {
  if (!event.value || ids.length !== 1) return;
  try {
    const created = await splitEventAt(event.value, ids[0]);
    showNotice(t("events.splitDone"));
    await router.push(`/events/${created}`);
  } catch (error) {
    showNotice(String(error));
  }
}

/** Shares the selection, or the whole event or trip. */
async function share(ids?: number[]) {
  const all = ids ?? (scope.value ? await api.listAssetIds(requireLibraryPath(), { scope: scope.value }, 0, 100_000) : []);
  const subtitle = event.value ? eventDates(event.value) : trip.value ? eventDates(trip.value) : "";
  openShare(all, title.value, subtitle);
}

async function onRemoveFromEvent(ids: number[]) {
  if (event.value) await removeFromEvent(event.value, ids);
}
const importLabel = ref("");
const title = computed(() => {
  if (scopeKind.value === "album") return album.value?.name ?? t("photos.album");
  if (scopeKind.value === "person") return person.value?.name ?? t("people.unnamedPerson");
  if (scopeKind.value === "event") return event.value ? eventTitle(event.value) : t("events.event");
  if (scopeKind.value === "trip") return trip.value ? tripTitle(trip.value) : t("events.trip");
  if (scopeKind.value === "import") return importLabel.value || t("photos.import");
  if (scopeKind.value === "map") return mapGroup.value.title;
  if (scopeKind.value === "member") {
    return family.value?.members.find((member) => member.id === routeId.value)?.name ?? t("nav.sectionFamily");
  }
  return t((route.meta.titleKey as string | undefined) ?? "nav.library");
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
        only_ids: scopeKind.value === "map" ? mapGroup.value.ids : null,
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
/** Thumbnails for the hover preview of a Years/Months card. */
function loadCardSamples(group: TimelineGroup) {
  if (!query.value) return Promise.resolve([]);
  const granularity = effectiveMode.value === "years" ? "year" : "month";
  return api.timelineSamples(requireLibraryPath(), query.value, granularity, group.key, 40);
}

/** Current index of an item in this view (to restore the scroll position). */
async function resolveIndex(id: number) {
  if (!query.value) return null;
  return (await api.getAssetNeighbors(requireLibraryPath(), query.value, id)).index;
}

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
  importLabel.value = session ? t("photos.importOf", { date: formatDate(session.started_at) }) : t("photos.import");
}
watch([routeId, scopeKind], loadImportLabel, { immediate: true });

const emptyMessage = computed(() => {
  if (search.value) return t("photos.empty.search", { query: search.value });
  switch (scopeKind.value) {
    case "favorites":
    case "hidden":
    case "deleted":
    case "album":
      return t(`photos.empty.${scopeKind.value}`);
    default:
      return t("photos.empty.default");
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
        <button v-if="scopeKind === 'map'" class="ghost back-to-map" @click="router.push('/map')">
          ‹ {{ $t("map.title") }}
        </button>
        <button v-else-if="scopeKind === 'person'" class="ghost back-to-map" @click="router.push('/people')">
          ‹ {{ $t("people.title") }}
        </button>
        <div class="breadcrumb">
          {{ title }}
          <span class="breadcrumb-count" v-if="!showCards">
            {{ $t("common.items", feed.count.value) }}
          </span>
        </div>
        <div v-if="isTimeline && !search" class="view-toggle">
          <button
            v-for="option in (['years', 'months', 'days', 'all'] as const)"
            :key="option"
            class="pill"
            :class="{ active: mode === option }"
            @click="setMode(option)"
          >
            {{ $t(`photos.modes.${option}`) }}
          </button>
        </div>
        <div v-else-if="trip" class="import-subtitle">{{ eventDates(trip) }}</div>
        <div v-else-if="event" class="import-subtitle">
          {{ [eventDates(event), eventPeople(event)].filter(Boolean).join(" · ") }}
        </div>
        <div v-else-if="isDeleted" class="import-subtitle">
          {{ $t("photos.retention", { days: settings.deleted_retention_days }) }}
        </div>
      </div>
      <div class="topbar-center">
        <div class="search">
          <span class="search-icon"></span>
          <input
            v-model="searchInput"
            type="search"
            data-search
            :placeholder="settings.content_search ? $t('photos.searchPlaceholderContent') : $t('photos.searchPlaceholder')"
            @keydown.escape="searchInput = ''"
          />
        </div>
      </div>
      <div class="topbar-right">
        <button v-if="event || trip" class="primary" @click="share()">{{ $t("share.button") }}</button>
        <template v-if="event">
          <button class="ghost" @click="renameEvent(event)">{{ $t("common.rename") }}</button>
          <button v-if="event.title" class="ghost" @click="resetEventTitle(event)">{{ $t("events.autoTitle") }}</button>
          <button v-if="previousEvent" class="ghost" @click="mergeWith(event, 'previous')">{{ $t("events.mergePrevious") }}</button>
          <button v-if="nextEvent" class="ghost" @click="mergeWith(event, 'next')">{{ $t("events.mergeNext") }}</button>
        </template>
        <template v-if="trip">
          <button class="ghost" @click="renameTrip(trip)">{{ $t("common.rename") }}</button>
          <button v-if="trip.title" class="ghost" @click="resetTripTitle(trip)">{{ $t("events.autoTitle") }}</button>
        </template>
        <template v-if="person">
          <button class="ghost" @click="namePerson(person)">
            {{ person.name ? $t("common.rename") : $t("people.addName") }}
          </button>
          <button v-if="person.name" class="ghost" @click="editBirthday(person)">{{ $t("people.birthday") }}</button>
        </template>
        <template v-if="album">
          <button class="ghost" @click="renameAlbum(album)">{{ $t("common.rename") }}</button>
          <button class="ghost" @click="onDeleteAlbum">{{ $t("nav.deleteAlbum") }}</button>
        </template>
        <button v-if="isDeleted" class="primary" :disabled="feed.count.value === 0" @click="emptyRecentlyDeleted">
          {{ $t("photos.emptyDeleted") }}
        </button>
        <button v-else class="primary" @click="openImportDialog">{{ $t("common.import") }}</button>
      </div>
    </header>

    <div class="library-toolbar">
      <div class="toolbar-left">
        <template v-if="selectionCount > 0">
          <div class="select"><span>{{ $t("common.selected", { n: selectionCount }) }}</span></div>
          <template v-if="isDeleted">
            <button class="ghost" @click="run(restoreAssets, true)">{{ $t("common.restore") }}</button>
          </template>
          <template v-else>
            <button class="ghost icon" :title="$t('photos.favoriteShortcut')" @click="run(toggleFavorite)">♥</button>
            <button class="ghost icon" :title="$t('photos.rotateLeft')" @click="run((ids) => rotate(ids, -1))">⟲</button>
            <button class="ghost icon" :title="$t('photos.rotateRight')" @click="run((ids) => rotate(ids, 1))">⟳</button>
            <button class="ghost" @click="run(openAlbumPicker)">{{ $t("photos.addToAlbum") }}</button>
            <button class="ghost" @click="run((ids) => openExport(ids))">{{ $t("common.export") }}</button>
            <button class="ghost" @click="run((ids) => share(ids))">{{ $t("share.button") }}</button>
            <button v-if="isHidden" class="ghost" @click="run((ids) => setHidden(ids, false), true)">
              {{ $t("common.unhide") }}
            </button>
            <button v-if="album" class="ghost" @click="run((ids) => removeFromAlbum(album!.id, ids), true)">
              {{ $t("photos.removeFromAlbum") }}
            </button>
            <template v-if="event">
              <button class="ghost" @click="run(onRemoveFromEvent, true)">{{ $t("events.removeFromEvent") }}</button>
              <button class="ghost" :disabled="selectionCount !== 1" :title="$t('events.splitHelp')" @click="run(splitHere, true)">
                {{ $t("events.splitHere") }}
              </button>
            </template>
            <button class="ghost" @click="deleteSelection">{{ $t("common.delete") }}</button>
          </template>
        </template>
      </div>
      <div class="toolbar-right">
        <label class="zoom" :title="$t('photos.thumbnailSize')">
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
        <select v-model="filter" class="detail-select" :title="$t('photos.filter')">
          <option value="all">{{ $t("photos.filters.all") }}</option>
          <option value="favorites">{{ $t("photos.filters.favorites") }}</option>
          <option value="photos">{{ $t("photos.filters.photos") }}</option>
          <option value="videos">{{ $t("photos.filters.videos") }}</option>
          <option value="offloaded">{{ $t("photos.filters.offloaded") }}</option>
          <option value="not_backed_up">{{ $t("photos.filters.notBackedUp") }}</option>
        </select>
        <select
          v-if="!isDeleted"
          class="detail-select"
          :value="settings.newest_first ? 'desc' : 'asc'"
          :title="$t('photos.sort')"
          @change="updateSettings({ newest_first: ($event.target as HTMLSelectElement).value === 'desc' })"
        >
          <option value="asc">{{ $t("photos.oldestFirst") }}</option>
          <option value="desc">{{ $t("photos.newestFirst") }}</option>
        </select>
      </div>
    </div>

    <TimelineCards
      v-if="showCards"
      :groups="cardGroups"
      :granularity="effectiveMode === 'years' ? 'year' : 'month'"
      :focus-key="cardFocusKey"
      :load-samples="loadCardSamples"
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
      :resolve-index="resolveIndex"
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
        <button class="context-item neutral" @click="run(restoreAssets, true)">{{ $t("common.restore") }}</button>
      </template>
      <template v-else>
        <button class="context-item neutral" @click="run((ids) => openAsset(ids[0]))">{{ $t("common.open") }}</button>
        <button class="context-item neutral" @click="run(toggleFavorite)">{{ $t("photos.favoriteToggle") }}</button>
        <button class="context-item neutral" @click="run((ids) => rotate(ids, 1))">{{ $t("photos.rotateRight") }}</button>
        <button class="context-item neutral" @click="run((ids) => rotate(ids, -1))">{{ $t("photos.rotateLeft") }}</button>
        <div class="context-separator"></div>
        <button class="context-item neutral" @click="run(openAlbumPicker)">{{ $t("photos.addToAlbumEllipsis") }}</button>
        <button class="context-item neutral" @click="run((ids) => share(ids))">{{ $t("share.button") }}</button>
        <button v-if="album" class="context-item neutral" @click="run((ids) => removeFromAlbum(album!.id, ids), true)">
          {{ $t("photos.removeFromAlbum") }}
        </button>
        <button class="context-item neutral" @click="run(openAdjustDate)">{{ $t("photos.adjustDate") }}</button>
        <div class="context-separator"></div>
        <button class="context-item neutral" @click="run((ids) => openExport(ids))">{{ $t("common.exportEllipsis") }}</button>
        <button class="context-item neutral" @click="run((ids) => openExport(ids, true))">{{ $t("photos.exportOriginal") }}</button>
        <button class="context-item neutral" @click="run((ids) => revealInFolder(ids[0]))">{{ $t("common.showInFileManager") }}</button>
        <div class="context-separator"></div>
        <button class="context-item neutral" @click="run((ids) => setOffload(ids, true))">{{ $t("photos.offload") }}</button>
        <button class="context-item neutral" @click="run((ids) => setOffload(ids, false))">{{ $t("photos.keepLocal") }}</button>
        <div class="context-separator"></div>
        <button v-if="isHidden" class="context-item neutral" @click="run((ids) => setHidden(ids, false), true)">
          {{ $t("common.unhide") }}
        </button>
        <button v-else class="context-item neutral" @click="run((ids) => setHidden(ids, true), true)">
          {{ $t("common.hide") }}
        </button>
        <button class="context-item" @click="deleteSelection">{{ $t("common.delete") }}</button>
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
