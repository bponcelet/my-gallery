// Library-wide state shared by every view.
import { computed, ref } from "vue";
import { api, type AlbumSummary } from "../api";

export const libraryPath = ref<string | null>(null);
/** Number of visible (not deleted, not hidden) assets in the library. */
export const assetCount = ref(0);
/** Incremented after every change to assets, so feeds and views reload. */
export const libraryVersion = ref(0);
export const albums = ref<AlbumSummary[]>([]);
export const isLibraryEmpty = computed(() => assetCount.value === 0);

let initialized: Promise<number> | null = null;

export function requireLibraryPath(): string {
  if (!libraryPath.value) {
    throw new Error("The library is not open yet.");
  }
  return libraryPath.value;
}

export async function refreshAlbums() {
  if (libraryPath.value) {
    albums.value = await api.listAlbums(libraryPath.value);
  }
}

/** Reloads counts, albums and every asset feed after a change. */
export async function notifyLibraryChanged() {
  if (!libraryPath.value) {
    return;
  }
  libraryVersion.value += 1;
  assetCount.value = await api.countAssets(libraryPath.value, { scope: { kind: "library" } });
  await refreshAlbums();
}

/**
 * Opens the configured library once; later calls await the same promise.
 * Resolves to the number of expired Recently Deleted items moved to the
 * Recycle Bin / Trash.
 */
export function initLibrary(): Promise<number> {
  initialized ??= (async () => {
    const init = await api.initLibrary();
    libraryPath.value = init.path;
    assetCount.value = init.asset_count;
    await refreshAlbums();
    const purged = await api.purgeDeletedAssets(init.path, false);
    if (purged > 0) {
      await notifyLibraryChanged();
    }
    return purged;
  })();
  return initialized;
}

export async function moveLibrary(path: string) {
  const updated = await api.setLibraryPath(path);
  libraryPath.value = updated.path;
  assetCount.value = updated.asset_count;
  libraryVersion.value += 1;
  await refreshAlbums();
  return updated.path;
}

export async function mergeLibrary(path: string) {
  const merged = await api.mergeLibrary(requireLibraryPath(), path);
  await notifyLibraryChanged();
  return merged;
}
