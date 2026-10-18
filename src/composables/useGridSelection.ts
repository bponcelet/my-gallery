import { computed, onBeforeUnmount, ref } from "vue";
import type { AssetTile } from "../api";
import { setSelection as setGlobalSelection } from "../stores/selection";
import type { AssetFeed } from "./useAssetFeed";

/**
 * Finder-style selection for a virtualized grid: click selects one item,
 * Cmd/Ctrl+click toggles, Shift+click or Shift+arrow extends a range. Ranges
 * are resolved in the database, so they work across pages not loaded yet.
 */
export function useGridSelection(feed: AssetFeed) {
  const selectedIds = ref<Set<number>>(new Set());
  const selectionCount = computed(() => selectedIds.value.size);
  /** Keyboard focus (and range anchor) index. */
  const focusIndex = ref<number | null>(null);
  let anchorIndex: number | null = null;

  function setSelection(next: Set<number>) {
    selectedIds.value = next;
    setGlobalSelection(Array.from(next));
  }

  async function selectRange(index: number, additive: boolean) {
    const start = Math.min(anchorIndex ?? index, index);
    const end = Math.max(anchorIndex ?? index, index);
    const ids = await feed.idsInRange(start, end);
    const next = additive ? new Set(selectedIds.value) : new Set<number>();
    ids.forEach((id) => next.add(id));
    setSelection(next);
  }

  async function onTileClick(event: MouseEvent, index: number, tile: AssetTile) {
    const toggle = event.metaKey || event.ctrlKey;
    focusIndex.value = index;
    if (event.shiftKey && anchorIndex !== null) {
      await selectRange(index, toggle);
      return;
    }
    anchorIndex = index;
    if (toggle) {
      const next = new Set(selectedIds.value);
      if (next.has(tile.id)) {
        next.delete(tile.id);
      } else {
        next.add(tile.id);
      }
      setSelection(next);
      return;
    }
    setSelection(new Set([tile.id]));
  }

  /** Keyboard navigation: moves the focus and selects, extending with Shift. */
  async function selectIndex(index: number, extend: boolean) {
    focusIndex.value = index;
    if (extend && anchorIndex !== null) {
      await selectRange(index, false);
      return;
    }
    anchorIndex = index;
    const [id] = await feed.idsInRange(index, index);
    if (id !== undefined) {
      setSelection(new Set([id]));
    }
  }

  async function selectAll() {
    if (feed.count.value === 0) return;
    setSelection(new Set(await feed.idsInRange(0, feed.count.value - 1)));
  }

  /** Right-click on an unselected tile selects only that tile. */
  function selectForContextMenu(index: number, tile: AssetTile) {
    if (!selectedIds.value.has(tile.id)) {
      anchorIndex = index;
      focusIndex.value = index;
      setSelection(new Set([tile.id]));
    }
  }

  function clearSelection() {
    anchorIndex = null;
    setSelection(new Set());
  }

  function selectedIdList() {
    return Array.from(selectedIds.value);
  }

  onBeforeUnmount(() => setGlobalSelection([]));

  return {
    selectedIds,
    selectionCount,
    focusIndex,
    onTileClick,
    selectIndex,
    selectAll,
    selectForContextMenu,
    clearSelection,
    selectedIdList,
  };
}
