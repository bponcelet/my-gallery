// Import flow: choose or drop sources, review new items, import them.
import { computed, reactive, ref } from "vue";
import { useRouter } from "vue-router";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import {
  api,
  type ImportCandidate,
  type ImportStatus,
  type ScanProgress,
  type ScannedAsset,
  type ScanTotals,
} from "../api";
import { showNotice } from "./useActions";
import { t } from "../i18n";
import { isLibraryEmpty, notifyLibraryChanged, requireLibraryPath } from "../stores/library";

const CHUNK_SIZE = 300;
const RENDER_STEP = 120;

const selectedSource = ref<string | null>(null);
const newAssets = ref<Array<ScannedAsset & { selected: boolean }>>([]);
const alreadyImported = ref<ScannedAsset[]>([]);
const scanTotals = ref<ScanTotals>({ files_scanned: 0, already_imported: 0, new_assets: 0 });
const isScanning = ref(false);
const scanProgress = ref(0);
const importStatus = ref<ImportStatus | null>(null);
const renderLimitNew = ref(RENDER_STEP);
const renderLimitImported = ref(RENDER_STEP);
const options = reactive({ album_id: null as number | null, albums_from_folders: false });
let scanToken = 0;

function scheduleChunk(fn: () => void) {
  if (typeof window.requestIdleCallback === "function") {
    window.requestIdleCallback(() => fn());
    return;
  }
  setTimeout(fn, 0);
}

export function useImport() {
  const router = useRouter();

  const selectedCount = computed(() => newAssets.value.filter((item) => item.selected).length);
  const allNewSelected = computed(
    () => newAssets.value.length > 0 && newAssets.value.every((item) => item.selected)
  );
  const visibleNewItems = computed(() => newAssets.value.slice(0, renderLimitNew.value));
  const visibleImportedItems = computed(() =>
    alreadyImported.value.slice(0, renderLimitImported.value)
  );
  const isImporting = computed(() => importStatus.value?.status === "running");
  const importProgressLabel = computed(() => {
    const status = importStatus.value;
    if (!status) {
      return "";
    }
    const done = status.files_imported + status.duplicates_skipped;
    return status.files_scanned > 0
      ? t("importView.progress", { done, total: status.files_scanned })
      : t("importView.starting");
  });

  /** Renders more candidates as the user scrolls near the end. */
  function renderMore() {
    renderLimitNew.value = Math.min(renderLimitNew.value + RENDER_STEP, newAssets.value.length);
    renderLimitImported.value = Math.min(
      renderLimitImported.value + RENDER_STEP,
      alreadyImported.value.length
    );
  }

  /** Scans files and folders (from the dialog or dropped on the window). */
  async function scanSources(sources: string[]) {
    if (sources.length === 0) {
      return;
    }
    const libraryPath = requireLibraryPath();
    selectedSource.value = sources.length === 1 ? sources[0] : t("common.selected", { n: sources.length });
    scanTotals.value = { files_scanned: 0, already_imported: 0, new_assets: 0 };
    newAssets.value = [];
    alreadyImported.value = [];
    renderLimitNew.value = 0;
    renderLimitImported.value = 0;
    scanProgress.value = 0;
    importStatus.value = null;
    isScanning.value = true;
    await router.push("/import");

    scanToken += 1;
    const currentToken = scanToken;
    const unlisten = await listen<ScanProgress>("scan_progress", (event) => {
      if (currentToken === scanToken) {
        scanProgress.value = event.payload.files_scanned;
      }
    });
    let result;
    try {
      result = await api.scanImportSources(libraryPath, sources);
    } catch (error) {
      showNotice(t("actions.scanFailed", { error: String(error) }));
      return;
    } finally {
      unlisten();
      if (currentToken === scanToken) {
        isScanning.value = false;
      }
    }
    if (currentToken !== scanToken) {
      return;
    }
    scanTotals.value = result.totals;

    const appendNew = (start: number) => {
      if (currentToken !== scanToken) return;
      const chunk = result.new_assets
        .slice(start, start + CHUNK_SIZE)
        .map((asset) => ({ ...asset, selected: true }));
      newAssets.value.push(...chunk);
      if (renderLimitNew.value === 0) {
        renderLimitNew.value = Math.min(RENDER_STEP, newAssets.value.length);
      }
      if (start + CHUNK_SIZE < result.new_assets.length) {
        scheduleChunk(() => appendNew(start + CHUNK_SIZE));
      }
    };
    const appendImported = (start: number) => {
      if (currentToken !== scanToken) return;
      alreadyImported.value.push(...result.already_imported.slice(start, start + CHUNK_SIZE));
      if (renderLimitImported.value === 0) {
        renderLimitImported.value = Math.min(RENDER_STEP, alreadyImported.value.length);
      }
      if (start + CHUNK_SIZE < result.already_imported.length) {
        scheduleChunk(() => appendImported(start + CHUNK_SIZE));
      }
    };
    appendNew(0);
    appendImported(0);
  }

  async function openImportDialog() {
    const selection = await open({
      directory: true,
      multiple: true,
      title: t("importView.chooseFolders"),
    });
    if (selection) {
      await scanSources(Array.isArray(selection) ? selection : [selection]);
    }
  }

  function toggleImportSelection(index: number) {
    const item = newAssets.value[index];
    if (item) {
      item.selected = !item.selected;
    }
  }

  function toggleSelectAll() {
    const shouldSelect = newAssets.value.some((item) => !item.selected);
    newAssets.value.forEach((item) => {
      item.selected = shouldSelect;
    });
  }

  async function pollImportStatus(importId: number) {
    const status = await api.getImportStatus(importId);
    importStatus.value = status;
    if (status.status === "running") {
      window.setTimeout(() => pollImportStatus(importId), 800);
      return;
    }
    if (status.errors.length > 0) {
      console.warn("[import] completed with errors", status.errors);
      showNotice(t("actions.importedWithErrors", { n: status.files_imported, errors: status.errors.length }));
    } else {
      showNotice(t("actions.imported", status.files_imported));
    }
    await notifyLibraryChanged();
    await router.replace(isLibraryEmpty.value ? "/empty" : "/library");
  }

  async function importSelected(all: boolean) {
    const selected = all ? newAssets.value : newAssets.value.filter((item) => item.selected);
    if (selected.length === 0) {
      return;
    }
    const payload: ImportCandidate[] = selected.map((item) => ({
      source_path: item.source_path,
      sha256: item.sha256,
      media_type: item.media_type,
    }));
    const importId = await api.importSelectedAssets(requireLibraryPath(), payload, {
      album_id: options.album_id,
      albums_from_folders: options.albums_from_folders,
    });
    importStatus.value = {
      import_id: importId,
      status: "running",
      files_scanned: selected.length,
      files_imported: 0,
      duplicates_skipped: 0,
      errors: [],
    };
    await pollImportStatus(importId);
  }

  return {
    selectedSource,
    newAssets,
    alreadyImported,
    scanTotals,
    isScanning,
    scanProgress,
    options,
    selectedCount,
    allNewSelected,
    visibleNewItems,
    visibleImportedItems,
    isImporting,
    importProgressLabel,
    renderMore,
    scanSources,
    openImportDialog,
    toggleImportSelection,
    toggleSelectAll,
    importSelected,
  };
}
