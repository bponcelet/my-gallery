// Background imports (Apple Photos libraries): saved jobs run by the
// backend, which keep going when dialogs close and after a restart.
import { computed, ref } from "vue";
import { ask } from "@tauri-apps/plugin-dialog";
import { listen } from "@tauri-apps/api/event";
import { api, type ImportJob } from "../api";
import { showNotice } from "../composables/useActions";
import { t } from "../i18n";
import { libraryPath, notifyLibraryChanged, requireLibraryPath } from "./library";
import { refreshStorage } from "./storage";

export const importJobs = ref<ImportJob[]>([]);

/** Jobs still to finish (running, waiting, paused or failed). */
export const activeImportJobs = computed(() =>
  importJobs.value.filter((job) => ["queued", "running", "paused", "failed"].includes(job.status))
);

export async function refreshImportJobs() {
  if (libraryPath.value) {
    importJobs.value = await api.listImportJobs(libraryPath.value);
  }
}

const ENDED = ["done", "cancelled"];
let listening = false;
let lastRefresh = 0;

/** Follows jobs; grids refresh as photos arrive and when a job ends. */
export async function watchImportJobs() {
  if (listening) return;
  listening = true;
  await refreshImportJobs();
  await listen<ImportJob>("import_job", async (event) => {
    const job = event.payload;
    const previous = importJobs.value.find((item) => item.id === job.id);
    importJobs.value = previous
      ? importJobs.value.map((item) => (item.id === job.id ? job : item))
      : [job, ...importJobs.value];
    const ended = ENDED.includes(job.status) && previous && !ENDED.includes(previous.status);
    if (ended && job.status === "done") {
      showNotice(t("importJobs.finished", { name: job.name, imported: job.imported, skipped: job.skipped, failed: job.failed }));
    }
    if (job.status === "failed" && previous?.status !== "failed") {
      showNotice(t("importJobs.failedNotice", { name: job.name, error: job.error ?? "" }));
    }
    // New photos appear while the import runs (at most every 5 seconds).
    if (ended || Date.now() - lastRefresh > 5000) {
      lastRefresh = Date.now();
      await Promise.all([notifyLibraryChanged(), refreshStorage()]);
    }
  });
}

export async function pauseImportJob(job: ImportJob) {
  await run(() => api.pauseImportJob(requireLibraryPath(), job.id));
}

export async function resumeImportJob(job: ImportJob) {
  await run(() => api.resumeImportJob(requireLibraryPath(), job.id));
}

export async function cancelImportJob(job: ImportJob) {
  const confirmed = await ask(t("importJobs.cancelConfirm", { name: job.name, done: job.done }), {
    title: t("importJobs.cancelTitle"),
    kind: "warning",
    okLabel: t("importJobs.stop"),
    cancelLabel: t("importJobs.keepGoing"),
  });
  if (!confirmed) return;
  await run(() => api.cancelImportJob(requireLibraryPath(), job.id));
}

async function run(action: () => Promise<void>) {
  try {
    await action();
  } catch (error) {
    showNotice(String(error));
  }
  await refreshImportJobs();
}
