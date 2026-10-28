<script lang="ts">
export type GridSection = { start: number; count: number; label: string };

/**
 * Where a grid was left: the item at the top of the view and how far into
 * its row (in rows), plus its id to find it again if items were added
 * before it. Unlike a pixel offset, it survives tile size and window
 * changes. Kept per `scrollKey` across navigation and app restarts.
 */
type GridAnchor = { index: number; fraction: number; id?: number };

const STORAGE_KEY = "grid-positions";
const MAX_SAVED = 50;
const positions = loadPositions();
let saveTimer = 0;

function loadPositions(): Map<string, GridAnchor> {
  try {
    return new Map(Object.entries(JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "{}")));
  } catch {
    return new Map();
  }
}

function rememberPosition(key: string, anchor: GridAnchor) {
  positions.delete(key);
  positions.set(key, anchor);
  while (positions.size > MAX_SAVED) positions.delete(positions.keys().next().value!);
  window.clearTimeout(saveTimer);
  saveTimer = window.setTimeout(() => {
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(Object.fromEntries(positions)));
    } catch {
      // Storage unavailable: positions are kept for this session only.
    }
  }, 500);
}
</script>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { fileSrc, type AssetTile } from "../api";
import { t } from "../i18n";

const props = withDefaults(
  defineProps<{
    count: number;
    tileAt: (index: number) => AssetTile | undefined;
    /** Key under which the scroll position is remembered across navigation. */
    scrollKey: string;
    selectedIds?: Set<number>;
    /** Date sections with headers; empty for a plain grid. */
    sections?: GridSection[];
    tileSize?: number;
    square?: boolean;
    focusIndex?: number | null;
    /** Index to scroll to when the grid first shows data (overrides the saved position). */
    initialIndex?: number | null;
    /** Current index of an item id (to find the remembered item again). */
    resolveIndex?: (id: number) => Promise<number | null>;
  }>(),
  {
    selectedIds: () => new Set<number>(),
    sections: () => [],
    tileSize: 170,
    square: false,
    focusIndex: null,
    initialIndex: null,
    resolveIndex: undefined,
  }
);

const emit = defineEmits<{
  range: [start: number, end: number];
  tileClick: [event: MouseEvent, index: number, tile: AssetTile];
  tileOpen: [index: number, tile: AssetTile];
  tileContextmenu: [event: MouseEvent, index: number, tile: AssetTile];
  navigate: [index: number, extend: boolean];
  activate: [index: number];
  deleteSelection: [];
  selectAll: [];
}>();

const GAP = 8;
const HEADER_HEIGHT = 44;
const BOTTOM_PADDING = 24;
const OVERSCAN_PX = 600;

type Row =
  | { kind: "header"; top: number; height: number; label: string }
  | { kind: "tiles"; top: number; height: number; start: number; length: number; section: number };

const scroller = ref<HTMLElement | null>(null);
const canvas = ref<HTMLElement | null>(null);
const width = ref(0);
const viewportHeight = ref(0);
const scrollTop = ref(0);
let resizeObserver: ResizeObserver | null = null;
let scrollRaf = 0;
let positioned = false;
/** Item at the top of the view; restored when the layout changes. */
let anchor: GridAnchor | null = null;
/** Offset set by `applyAnchor`: its scroll event keeps the anchor as is. */
let appliedTop = -1;
/** Positions are recorded only once the initial one is restored, so an early
 * scroll event cannot overwrite the remembered position. */
let ready = false;

const columns = computed(() =>
  Math.max(1, Math.floor((width.value + GAP) / (props.tileSize + GAP)))
);
const tileWidth = computed(() => (width.value - GAP * (columns.value - 1)) / columns.value);
const tileHeight = computed(() => (props.square ? tileWidth.value : tileWidth.value * 0.75));
const rowHeight = computed(() => tileHeight.value + GAP);

const effectiveSections = computed<GridSection[]>(() =>
  props.sections.length > 0 ? props.sections : [{ start: 0, count: props.count, label: "" }]
);
const hasHeaders = computed(() => props.sections.length > 0);

const layout = computed(() => {
  const rows: Row[] = [];
  /** Top of the first tile row of each section. */
  const sectionTops: number[] = [];
  let top = 0;
  if (width.value > 0) {
    effectiveSections.value.forEach((section, sectionIndex) => {
      if (hasHeaders.value) {
        rows.push({ kind: "header", top, height: HEADER_HEIGHT, label: section.label });
        top += HEADER_HEIGHT;
      }
      sectionTops.push(top);
      for (let offset = 0; offset < section.count; offset += columns.value) {
        rows.push({
          kind: "tiles",
          top,
          height: rowHeight.value,
          start: section.start + offset,
          length: Math.min(columns.value, section.count - offset),
          section: sectionIndex,
        });
        top += rowHeight.value;
      }
    });
  }
  return { rows, sectionTops, height: top + BOTTOM_PADDING };
});

/** First row whose bottom edge is below `y` (binary search). */
function firstRowBelow(y: number): number {
  const rows = layout.value.rows;
  let low = 0;
  let high = rows.length;
  while (low < high) {
    const mid = (low + high) >> 1;
    if (rows[mid].top + rows[mid].height < y) {
      low = mid + 1;
    } else {
      high = mid;
    }
  }
  return low;
}

const visibleRows = computed(() => {
  const rows = layout.value.rows;
  const result: Row[] = [];
  const bottom = scrollTop.value + viewportHeight.value + OVERSCAN_PX;
  for (let i = firstRowBelow(scrollTop.value - OVERSCAN_PX); i < rows.length && rows[i].top <= bottom; i++) {
    result.push(rows[i]);
  }
  return result;
});

const cells = computed(() => {
  const result: Array<{ index: number; top: number; left: number; tile?: AssetTile }> = [];
  for (const row of visibleRows.value) {
    if (row.kind !== "tiles") continue;
    for (let col = 0; col < row.length; col++) {
      const index = row.start + col;
      result.push({ index, top: row.top, left: col * (tileWidth.value + GAP), tile: props.tileAt(index) });
    }
  }
  return result;
});

const headers = computed(() =>
  visibleRows.value.filter((row): row is Extract<Row, { kind: "header" }> => row.kind === "header")
);

/** Label of the section at the top of the viewport (floating date). */
const floatingLabel = computed(() => {
  if (!hasHeaders.value || scrollTop.value < HEADER_HEIGHT) return "";
  const row = layout.value.rows[firstRowBelow(scrollTop.value)];
  return row?.kind === "tiles" ? effectiveSections.value[row.section]?.label ?? "" : "";
});

watch(
  cells,
  (current) => {
    if (current.length > 0) {
      emit("range", current[0].index, current[current.length - 1].index);
    }
  },
  { immediate: true }
);

/** Top offset of the tile at `index`. */
function tileTop(index: number): number | null {
  const sections = effectiveSections.value;
  const sectionIndex = sections.findIndex((s) => index >= s.start && index < s.start + s.count);
  if (sectionIndex < 0) return null;
  const offset = index - sections[sectionIndex].start;
  return layout.value.sectionTops[sectionIndex] + Math.floor(offset / columns.value) * rowHeight.value;
}

function scrollIndexIntoView(index: number, alignStart = false) {
  const el = scroller.value;
  const top = tileTop(index);
  if (!el || top === null) return;
  const headerSpace = hasHeaders.value ? HEADER_HEIGHT : 0;
  if (alignStart || top - headerSpace < el.scrollTop) {
    el.scrollTop = Math.max(0, top - headerSpace);
  } else if (top + tileHeight.value > el.scrollTop + el.clientHeight) {
    el.scrollTop = top + tileHeight.value - el.clientHeight;
  }
  scrollTop.value = el.scrollTop;
}

/** The first item of the top row in view, and how far into that row. */
function computeAnchor(): GridAnchor | null {
  const rows = layout.value.rows;
  for (let i = firstRowBelow(scrollTop.value + 1); i < rows.length; i++) {
    const row = rows[i];
    if (row.kind !== "tiles") continue;
    const fraction = (scrollTop.value - row.top) / rowHeight.value;
    const id = props.tileAt(row.start)?.id ?? (anchor?.index === row.start ? anchor.id : undefined);
    return { index: row.start, fraction, id };
  }
  return null;
}

/** Scrolls so the anchored item is back at the top of the view. */
function applyAnchor(target: GridAnchor) {
  const el = scroller.value;
  if (!el || props.count === 0) return;
  const top = tileTop(Math.min(target.index, props.count - 1));
  if (top === null) return;
  el.scrollTop = Math.max(0, top + target.fraction * rowHeight.value);
  scrollTop.value = appliedTop = el.scrollTop;
}

function measure() {
  if (canvas.value) width.value = canvas.value.clientWidth;
  if (scroller.value) viewportHeight.value = scroller.value.clientHeight;
}

function onScroll() {
  if (scrollRaf) return;
  scrollRaf = requestAnimationFrame(() => {
    scrollRaf = 0;
    if (!scroller.value) return;
    scrollTop.value = scroller.value.scrollTop;
    if (scrollTop.value === appliedTop || !ready) return;
    appliedTop = -1;
    anchor = computeAnchor();
    if (anchor) rememberPosition(props.scrollKey, anchor);
  });
}

/** Initial position: the requested index, or the remembered item. */
async function positionOnce() {
  if (positioned || !scroller.value || props.count === 0 || width.value === 0) return;
  positioned = true;
  await nextTick();
  if (props.initialIndex !== null && props.initialIndex !== undefined) {
    scrollIndexIntoView(props.initialIndex, true);
    anchor = computeAnchor();
    ready = true;
    return;
  }
  const saved = positions.get(props.scrollKey);
  if (!saved) {
    ready = true;
    return;
  }
  let index = saved.index;
  if (saved.id !== undefined && props.resolveIndex) {
    // Items added before it (e.g. newest first) moved it: find it by id.
    const found = await props.resolveIndex(saved.id).catch(() => null);
    if (found !== null) index = found;
  }
  anchor = { ...saved, index };
  applyAnchor(anchor);
  ready = true;
}

function onKeydown(event: KeyboardEvent) {
  const modifier = event.metaKey || event.ctrlKey;
  if (modifier && event.key.toLowerCase() === "a") {
    event.preventDefault();
    emit("selectAll");
    return;
  }
  if (event.key === "Delete" || event.key === "Backspace") {
    event.preventDefault();
    emit("deleteSelection");
    return;
  }
  if (props.count === 0) return;
  const current = props.focusIndex ?? -1;
  if ((event.key === "Enter" || event.key === " ") && current >= 0) {
    event.preventDefault();
    emit("activate", current);
    return;
  }
  const steps: Record<string, number> = {
    ArrowLeft: -1,
    ArrowRight: 1,
    ArrowUp: -columns.value,
    ArrowDown: columns.value,
  };
  let next: number | null = null;
  if (event.key in steps) {
    next = current < 0 ? 0 : current + steps[event.key];
  } else if (event.key === "Home") {
    next = 0;
  } else if (event.key === "End") {
    next = props.count - 1;
  }
  if (next !== null) {
    event.preventDefault();
    next = Math.min(props.count - 1, Math.max(0, next));
    scrollIndexIntoView(next);
    emit("navigate", next, event.shiftKey);
  }
}

function placeholderLabel(tile: AssetTile) {
  if (tile.media_type === "video") return t("grid.video");
  const ext = tile.file_name.split(".").pop();
  return ext && ext !== tile.file_name ? ext.toUpperCase() : t("grid.photo");
}

function formatDuration(seconds: number | null) {
  if (seconds === null || !Number.isFinite(seconds)) return t("grid.video");
  const total = Math.round(seconds);
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const secs = String(total % 60).padStart(2, "0");
  return hours > 0 ? `${hours}:${String(minutes).padStart(2, "0")}:${secs}` : `${minutes}:${secs}`;
}

watch(() => props.scrollKey, () => {
  positioned = false;
  ready = false;
  positionOnce();
});
watch([() => props.count, width], () => positionOnce());
// Zoom slider, square tiles or window resize: keep the same photos in view.
watch(
  [columns, rowHeight],
  () => {
    if (positioned && anchor) applyAnchor(anchor);
  },
  { flush: "post" }
);
watch(
  () => props.focusIndex,
  (index) => {
    if (index !== null && index !== undefined) scrollIndexIntoView(index);
  }
);

onMounted(() => {
  resizeObserver = new ResizeObserver(measure);
  if (scroller.value) resizeObserver.observe(scroller.value);
  if (canvas.value) resizeObserver.observe(canvas.value);
  measure();
  positionOnce();
});

onBeforeUnmount(() => {
  resizeObserver?.disconnect();
  if (scrollRaf) cancelAnimationFrame(scrollRaf);
});

defineExpose({ focus: () => scroller.value?.focus(), scrollIndexIntoView });
</script>

<template>
  <div class="vgrid-wrapper">
    <div v-if="floatingLabel" class="vgrid-floating">{{ floatingLabel }}</div>
    <div ref="scroller" class="vgrid" tabindex="0" @scroll.passive="onScroll" @keydown="onKeydown">
      <div ref="canvas" class="vgrid-canvas" :style="{ height: `${layout.height}px` }">
        <div
          v-for="header in headers"
          :key="`h${header.top}`"
          class="vgrid-header"
          :style="{ transform: `translateY(${header.top}px)`, height: `${HEADER_HEIGHT}px` }"
        >
          {{ header.label }}
        </div>
        <div
          v-for="cell in cells"
          :key="cell.index"
          class="vgrid-tile"
          :class="{
            selected: cell.tile && selectedIds.has(cell.tile.id),
            focused: cell.index === focusIndex,
            square,
          }"
          :style="{
            width: `${tileWidth}px`,
            height: `${tileHeight}px`,
            transform: `translate(${cell.left}px, ${cell.top}px)`,
          }"
          @click="cell.tile && emit('tileClick', $event, cell.index, cell.tile)"
          @dblclick="cell.tile && emit('tileOpen', cell.index, cell.tile)"
          @contextmenu.prevent="cell.tile && emit('tileContextmenu', $event, cell.index, cell.tile)"
        >
          <template v-if="cell.tile">
            <img
              v-if="cell.tile.thumb_path"
              class="vgrid-image"
              :src="fileSrc(cell.tile.thumb_path, cell.tile.thumb_version)"
              :alt="cell.tile.file_name"
              decoding="async"
              draggable="false"
            />
            <div v-else class="vgrid-placeholder" :title="cell.tile.file_name">
              {{ placeholderLabel(cell.tile) }}
            </div>
            <span v-if="cell.tile.favorite" class="vgrid-favorite" :title="$t('grid.favorite')">♥</span>
            <span v-if="cell.tile.offloaded" class="vgrid-cloud" :title="$t('grid.offloaded')">☁</span>
            <span v-if="cell.tile.media_type === 'video'" class="vgrid-badge">
              {{ formatDuration(cell.tile.duration) }}
            </span>
          </template>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.vgrid-wrapper {
  position: relative;
  flex: 1;
  min-height: 0;
  display: flex;
  /* Extend to the content edges so the scrollbar sits at the window edge. */
  margin: 0 -28px -24px;
}

.vgrid {
  flex: 1;
  overflow-y: auto;
  outline: none;
}

.vgrid-canvas {
  position: relative;
  margin: 0 28px;
}

.vgrid-floating {
  position: absolute;
  top: 8px;
  left: 40px;
  z-index: 5;
  padding: 6px 12px;
  border-radius: 999px;
  background: rgba(15, 23, 42, 0.72);
  color: #ffffff;
  font-size: 13px;
  font-weight: 600;
  pointer-events: none;
  backdrop-filter: blur(6px);
}

.vgrid-header {
  position: absolute;
  top: 0;
  left: 0;
  right: 0;
  display: flex;
  align-items: flex-end;
  padding-bottom: 10px;
  font-size: 15px;
  font-weight: 700;
  color: #111827;
}

.vgrid-tile {
  position: absolute;
  top: 0;
  left: 0;
  background: #f1f5f9;
  border-radius: 4px;
  overflow: hidden;
  cursor: default;
  outline: 0 solid transparent;
}

.vgrid-tile.selected {
  outline: 3px solid #4338ca;
  outline-offset: -3px;
}

.vgrid-tile.selected .vgrid-image {
  opacity: 0.85;
}

.vgrid:focus-visible .vgrid-tile.focused {
  box-shadow: 0 0 0 2px #ffffff, 0 0 0 4px #6366f1;
}

.vgrid-image {
  width: 100%;
  height: 100%;
  object-fit: contain;
  display: block;
  background: #ffffff;
}

.vgrid-tile.square .vgrid-image {
  object-fit: cover;
}

.vgrid-placeholder {
  width: 100%;
  height: 100%;
  display: flex;
  align-items: center;
  justify-content: center;
  font-size: 12px;
  font-weight: 700;
  letter-spacing: 0.08em;
  color: #64748b;
  background: #e2e8f0;
}

.vgrid-favorite {
  position: absolute;
  left: 7px;
  bottom: 4px;
  color: #ffffff;
  font-size: 15px;
  text-shadow: 0 1px 3px rgba(0, 0, 0, 0.6);
}

.vgrid-cloud {
  position: absolute;
  right: 6px;
  top: 6px;
  padding: 1px 6px;
  border-radius: 999px;
  background: rgba(15, 23, 42, 0.7);
  color: #ffffff;
  font-size: 12px;
  line-height: 16px;
}

.vgrid-badge {
  position: absolute;
  right: 6px;
  bottom: 6px;
  background: rgba(15, 23, 42, 0.7);
  color: #ffffff;
  padding: 2px 7px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
}
</style>
