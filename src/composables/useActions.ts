// Actions on assets and albums shared by the menu bar, context menus,
// keyboard shortcuts and the viewer, plus the state of their dialogs.
import { reactive, ref } from "vue";
import { listen } from "@tauri-apps/api/event";
import { ask, open } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import {
  api,
  type AlbumSummary,
  type DateAdjustment,
  type ExportOptions,
  type PhotosImportOptions,
  type PhotosLibrarySummary,
  type TaskProgress,
  type TaskReport,
} from "../api";
import { t } from "../i18n";
import { notifyLibraryChanged, refreshAlbums, requireLibraryPath } from "../stores/library";
import { refreshStorage, targets } from "../stores/storage";

type PromptState = {
  open: boolean;
  title: string;
  value: string;
  confirmLabel: string;
  inputType: "text" | "date";
  /** Confirming an empty field gives "" (to clear a value) instead of null. */
  allowEmpty: boolean;
  resolve: ((value: string | null) => void) | null;
};

export const dialogs = reactive({
  prompt: { open: false, title: "", value: "", confirmLabel: "OK", inputType: "text", allowEmpty: false, resolve: null } as PromptState,
  albumPicker: { open: false, ids: [] as number[] },
  exportAssets: { open: false, ids: [] as number[], original: false },
  adjustDate: { open: false, ids: [] as number[] },
  photosLibrary: {
    open: false,
    path: "",
    summary: null as PhotosLibrarySummary | null,
    error: "",
  },
  shortcuts: false,
});

/** Long-running task shown in the status toast. */
export const activeTask = ref<{ label: string; done: number; total: number } | null>(null);
/** Short message shown in the status toast. */
export const notice = ref<string | null>(null);
let noticeTimer = 0;

export function showNotice(text: string) {
  notice.value = text;
  window.clearTimeout(noticeTimer);
  noticeTimer = window.setTimeout(() => (notice.value = null), 5000);
}

/** In-app replacement for `window.prompt`, which some webviews do not implement. */
export function promptText(
  title: string,
  initial = "",
  confirmLabel = "OK",
  options: { inputType?: "text" | "date"; allowEmpty?: boolean } = {}
): Promise<string | null> {
  dialogs.prompt.resolve?.(null);
  return new Promise((resolve) => {
    Object.assign(dialogs.prompt, {
      open: true,
      title,
      value: initial,
      confirmLabel,
      inputType: options.inputType ?? "text",
      allowEmpty: options.allowEmpty ?? false,
      resolve,
    });
  });
}

/** `null` cancels; empty text gives "" when the prompt allows it. */
export function closePrompt(value: string | null) {
  const { resolve, allowEmpty } = dialogs.prompt;
  Object.assign(dialogs.prompt, { open: false, resolve: null });
  if (value === null) return resolve?.(null);
  const text = value.trim();
  resolve?.(text || allowEmpty ? text : null);
}

// --- Albums -----------------------------------------------------------------

export async function createAlbum(name?: string): Promise<AlbumSummary | null> {
  const albumName = name ?? (await promptText(t("actions.newAlbum"), "", t("common.create")));
  if (!albumName) {
    return null;
  }
  const created = await api.createAlbum(requireLibraryPath(), albumName);
  await refreshAlbums();
  return created;
}

export async function renameAlbum(album: AlbumSummary) {
  const name = await promptText(t("actions.renameAlbum"), album.name, t("common.rename"));
  if (name && name !== album.name) {
    await api.renameAlbum(requireLibraryPath(), album.id, name);
    await refreshAlbums();
  }
}

export async function deleteAlbum(album: AlbumSummary): Promise<boolean> {
  const confirmed = await ask(t("actions.deleteAlbumConfirm", { name: album.name }), {
    title: t("actions.deleteAlbumTitle"),
    kind: "warning",
    okLabel: t("common.delete"),
    cancelLabel: t("common.cancel"),
  });
  if (confirmed) {
    await api.deleteAlbum(requireLibraryPath(), album.id);
    await refreshAlbums();
  }
  return confirmed;
}

export async function addToAlbum(albumId: number, ids: number[]) {
  const added = await api.addAssetsToAlbum(requireLibraryPath(), albumId, ids);
  await notifyLibraryChanged();
  return added;
}

export async function removeFromAlbum(albumId: number, ids: number[]) {
  await api.removeAssetsFromAlbum(requireLibraryPath(), albumId, ids);
  await notifyLibraryChanged();
}

export function openAlbumPicker(ids: number[]) {
  if (ids.length > 0) {
    Object.assign(dialogs.albumPicker, { open: true, ids });
  }
}

// --- Asset edits ------------------------------------------------------------

export async function setFavorite(ids: number[], favorite: boolean) {
  if (ids.length === 0) return;
  await api.setFavorite(requireLibraryPath(), ids, favorite);
  await notifyLibraryChanged();
}

/** Favorites all assets unless the first one already is, like Photos. */
export async function toggleFavorite(ids: number[]) {
  if (ids.length === 0) return;
  const first = await api.getAsset(requireLibraryPath(), ids[0]);
  await setFavorite(ids, !first?.favorite);
}

export async function setHidden(ids: number[], hidden: boolean) {
  if (ids.length === 0) return;
  await api.setHidden(requireLibraryPath(), ids, hidden);
  await notifyLibraryChanged();
  showNotice(hidden ? t("actions.hidden", ids.length) : t("actions.unhidden", ids.length));
}

export async function rotate(ids: number[], quarters: number) {
  if (ids.length === 0) return;
  await api.rotateAssets(requireLibraryPath(), ids, quarters);
  await notifyLibraryChanged();
}

export async function deleteAssets(ids: number[]) {
  if (ids.length === 0) return;
  await api.deleteAssets(requireLibraryPath(), ids);
  await notifyLibraryChanged();
  showNotice(t("actions.deleted", ids.length));
}

export async function restoreAssets(ids: number[]) {
  if (ids.length === 0) return;
  await api.restoreAssets(requireLibraryPath(), ids);
  await notifyLibraryChanged();
}

export async function emptyRecentlyDeleted() {
  const confirmed = await ask(t("actions.emptyDeletedConfirm"), {
    title: t("actions.emptyDeletedTitle"),
    kind: "warning",
    okLabel: t("common.delete"),
    cancelLabel: t("common.cancel"),
  });
  if (confirmed) {
    await api.purgeDeletedAssets(requireLibraryPath(), true);
    await notifyLibraryChanged();
  }
}

export function openAdjustDate(ids: number[]) {
  if (ids.length > 0) {
    Object.assign(dialogs.adjustDate, { open: true, ids });
  }
}

export async function adjustDates(ids: number[], adjustment: DateAdjustment) {
  await api.adjustDates(requireLibraryPath(), ids, adjustment);
  await notifyLibraryChanged();
}

// --- Storage -----------------------------------------------------------------

/**
 * Offloads originals (removed locally once a verified copy is on a reachable
 * storage location) or keeps them on this computer (downloaded back).
 */
export async function setOffload(ids: number[], offload: boolean) {
  if (ids.length === 0) return;
  if (offload && targets.value.length === 0) {
    showNotice(t("actions.addStorageFirst"));
    return;
  }
  await api.setOffload(requireLibraryPath(), ids, offload);
  await Promise.all([notifyLibraryChanged(), refreshStorage()]);
  showNotice(offload ? t("actions.offloadQueued", ids.length) : t("actions.keepQueued", ids.length));
}

export async function revealInFolder(id: number) {
  const asset = await api.getAsset(requireLibraryPath(), id);
  if (!asset) return;
  try {
    // Offloaded originals are fetched first, then shown from the local cache.
    const path = asset.offloaded ? await api.fetchOriginal(requireLibraryPath(), id) : asset.original_path;
    await revealItemInDir(path);
  } catch (error) {
    showNotice(String(error));
  }
}

// --- Long-running tasks ---------------------------------------------------------

/** Shows a task's progress (`task_progress` events) while `run` works. */
export async function trackProgress<T>(label: string, task: string, run: () => Promise<T>): Promise<T> {
  activeTask.value = { label, done: 0, total: 0 };
  const unlisten = await listen<TaskProgress>("task_progress", (event) => {
    if (event.payload.task === task && activeTask.value) {
      activeTask.value = { label, done: event.payload.done, total: event.payload.total };
    }
  });
  try {
    return await run();
  } finally {
    unlisten();
    activeTask.value = null;
  }
}

async function runTask(label: string, task: string, run: () => Promise<TaskReport>) {
  activeTask.value = { label, done: 0, total: 0 };
  const unlisten = await listen<TaskProgress>("task_progress", (event) => {
    if (event.payload.task === task && activeTask.value) {
      activeTask.value = { label, done: event.payload.done, total: event.payload.total };
    }
  });
  try {
    const report = await run();
    const failures = report.failed.length;
    const skipped = report.skipped > 0 ? t("actions.taskSkipped", { n: report.skipped }) : "";
    const failed =
      failures > 0 ? t("actions.taskFailed", { n: failures, examples: report.failed.slice(0, 3).join("; ") }) : "";
    showNotice(`${t("actions.taskDone", { task: label, n: report.succeeded }, report.succeeded)}${skipped}${failed}.`);
    if (failures > 0) {
      console.warn(`[${task}] failures`, report.failed);
    }
    return report;
  } catch (error) {
    showNotice(t("actions.taskError", { task: label, error: String(error) }));
    throw error;
  } finally {
    unlisten();
    activeTask.value = null;
  }
}

export function openExport(ids: number[], original = false) {
  if (ids.length > 0) {
    Object.assign(dialogs.exportAssets, { open: true, ids, original });
  }
}

export function exportAssets(ids: number[], options: ExportOptions) {
  return runTask(t("actions.tasks.export"), "export", () => api.exportAssets(requireLibraryPath(), ids, options));
}

// --- Apple Photos library import ----------------------------------------------------

const isMac = navigator.userAgent.includes("Mac");

/**
 * Picks a Photos library and shows what it contains. On macOS a
 * `.photoslibrary` is a package (picked as a file); elsewhere it is a folder.
 */
export async function chooseApplePhotosLibrary() {
  const picked = await open(
    isMac
      ? {
          multiple: false,
          title: t("dialogs.photos.pickMac"),
          filters: [{ name: t("dialogs.photos.filterName"), extensions: ["photoslibrary"] }],
        }
      : { directory: true, multiple: false, title: t("dialogs.photos.pickOther") }
  );
  if (!picked || Array.isArray(picked)) return;
  Object.assign(dialogs.photosLibrary, { open: true, path: picked, summary: null, error: "" });
  try {
    dialogs.photosLibrary.summary = await api.scanPhotosLibrary(picked);
  } catch (error) {
    dialogs.photosLibrary.error = String(error);
  }
}

/** Starts the import as a background job: it continues when the dialog
 * closes, can be paused, and resumes after the app restarts. */
export async function importApplePhotosLibrary(options: PhotosImportOptions) {
  const path = dialogs.photosLibrary.path;
  dialogs.photosLibrary.open = false;
  try {
    const job = await api.startPhotosImport(requireLibraryPath(), path, options);
    showNotice(t("importJobs.started", { name: job.name }));
  } catch (error) {
    showNotice(t("actions.taskError", { task: t("actions.tasks.photosImport"), error: String(error) }));
  }
  const { refreshImportJobs } = await import("../stores/importJobs");
  await refreshImportJobs();
}

export async function rebuildThumbnails() {
  await runTask(t("actions.tasks.rebuild"), "rebuild_thumbnails", () =>
    api.rebuildThumbnails(requireLibraryPath())
  );
  await notifyLibraryChanged();
}
