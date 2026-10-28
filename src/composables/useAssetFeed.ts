import { ref, shallowRef, watch } from "vue";
import { api, queryKey, type AssetQuery, type AssetTile, type Granularity, type TimelineGroup } from "../api";
import { libraryPath, libraryVersion } from "../stores/library";

const PAGE_SIZE = 200;

export type AssetFeed = ReturnType<typeof useAssetFeed>;

/**
 * Paged, lazily loaded list of the assets matching a query.
 *
 * Only the count (and, when `sections` returns a granularity, the timeline
 * groups) is fetched up front; tiles are fetched page by page as the grid
 * requests visible ranges. The feed reloads when the query, the library or
 * `libraryVersion` changes, keeping previous tiles on screen until fresh pages
 * arrive to avoid flicker.
 */
export function useAssetFeed(
  query: () => AssetQuery | null,
  sections: () => Granularity | null = () => null
) {
  const count = ref(0);
  const isLoaded = ref(false);
  const groups = shallowRef<TimelineGroup[]>([]);
  /** Bumped when page data changes, so `tileAt` callers re-render. */
  const revision = ref(0);

  let pages = new Map<number, AssetTile[]>();
  let stalePages = new Map<number, AssetTile[]>();
  let pending = new Set<number>();
  let generation = 0;
  let lastRange: [number, number] = [0, -1];

  function current() {
    const activeQuery = query();
    const path = libraryPath.value;
    return activeQuery && path ? { query: activeQuery, path } : null;
  }

  /** `keepStale`: show previous tiles until refreshed (same query only). */
  async function reload(keepStale = true) {
    generation += 1;
    const gen = generation;
    stalePages = !keepStale ? new Map() : pages.size > 0 ? pages : stalePages;
    pages = new Map();
    pending = new Set();
    const target = current();
    if (!target) {
      count.value = 0;
      groups.value = [];
      revision.value += 1;
      return;
    }
    const granularity = sections();
    const [total, timeline] = await Promise.all([
      api.countAssets(target.path, target.query),
      granularity ? api.getTimeline(target.path, target.query, granularity, false) : Promise.resolve([]),
    ]);
    if (gen !== generation) {
      return;
    }
    count.value = total;
    groups.value = timeline;
    isLoaded.value = true;
    revision.value += 1;
    ensureRange(lastRange[0], lastRange[1]);
  }

  async function loadPage(page: number) {
    const target = current();
    if (!target) {
      return;
    }
    const gen = generation;
    pending.add(page);
    try {
      const tiles = await api.listAssets(target.path, target.query, page * PAGE_SIZE, PAGE_SIZE);
      if (gen !== generation) {
        return;
      }
      pages.set(page, tiles);
      stalePages.delete(page);
      revision.value += 1;
    } finally {
      if (gen === generation) {
        pending.delete(page);
      }
    }
  }

  /** Makes sure the tiles of indexes `start..=end` are loaded or loading. */
  function ensureRange(start: number, end: number) {
    lastRange = [start, end];
    if (end < start || count.value === 0) {
      return;
    }
    const last = Math.min(end, count.value - 1);
    for (let page = Math.floor(start / PAGE_SIZE); page <= Math.floor(last / PAGE_SIZE); page++) {
      if (!pages.has(page) && !pending.has(page)) {
        void loadPage(page);
      }
    }
  }

  function tileAt(index: number): AssetTile | undefined {
    void revision.value;
    const page = Math.floor(index / PAGE_SIZE);
    return (pages.get(page) ?? stalePages.get(page))?.[index % PAGE_SIZE];
  }

  /** Ids of the assets at indexes `start..=end`, fetched from the database. */
  async function idsInRange(start: number, end: number): Promise<number[]> {
    const target = current();
    if (!target || end < start) {
      return [];
    }
    return api.listAssetIds(target.path, target.query, start, end - start + 1);
  }

  watch(
    [() => {
      const activeQuery = query();
      return activeQuery ? queryKey(activeQuery) : "";
    }, sections, libraryPath, libraryVersion],
    (next, previous) => {
      const sameQuery =
        previous !== undefined && next[0] === previous[0] && next[1] === previous[1] && next[2] === previous[2];
      void reload(sameQuery);
    },
    { immediate: true }
  );

  return { count, isLoaded, groups, tileAt, ensureRange, idsInRange, reload };
}
