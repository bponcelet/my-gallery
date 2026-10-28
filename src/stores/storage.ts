// Storage locations (NAS, external drives) and backup/offload progress.
import { computed, ref } from "vue";
import { listen } from "@tauri-apps/api/event";
import { api, type StorageSummary, type SyncStatus, type TargetStatus } from "../api";
import { t } from "../i18n";
import { refreshFamily } from "./family";
import { libraryPath, notifyLibraryChanged } from "./library";

export const targets = ref<TargetStatus[]>([]);
export const summary = ref<StorageSummary | null>(null);
export const syncStatus = ref<SyncStatus | null>(null);

const PHASES = ["verify", "backup", "share", "receive", "snapshot", "offload", "recall"];

/** One-line activity text for the sidebar. */
export const activityLabel = computed(() => {
  const status = syncStatus.value;
  if (status?.running && PHASES.includes(status.phase)) {
    const counter = status.total > 1 ? ` ${status.done}/${status.total}` : "";
    const where = status.target ? ` · ${status.target}` : "";
    return `${t(`storage.phases.${status.phase}`)}${counter}${where}`;
  }
  if (targets.value.length === 0) return "";
  const offline = targets.value.filter((target) => target.enabled && !target.online);
  if (offline.length > 0) return t("storage.offline", { names: offline.map((target) => target.name).join(", ") });
  const s = summary.value;
  if (s && s.backed_up < s.assets) return t("storage.notBackedUp", s.assets - s.backed_up);
  return t("storage.allBackedUp");
});

export async function refreshStorage() {
  if (!libraryPath.value) return;
  [targets.value, summary.value] = await Promise.all([
    api.listStorageTargets(libraryPath.value),
    api.storageSummary(libraryPath.value),
  ]);
}

let listening = false;

/** Follows sync progress; refreshes counts and grids when a run finishes. */
export async function watchSync() {
  if (listening) return;
  listening = true;
  syncStatus.value = await api.getSyncStatus();
  await listen<SyncStatus>("sync_status", async (event) => {
    const wasRunning = syncStatus.value?.running ?? false;
    syncStatus.value = event.payload;
    if (wasRunning && !event.payload.running) {
      await Promise.all([refreshStorage(), refreshFamily()]);
      await notifyLibraryChanged();
    }
  });
  await refreshStorage();
}
