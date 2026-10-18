// Background analysis (place names, then on-device models) and AI models.
import { computed, ref } from "vue";
import { listen } from "@tauri-apps/api/event";
import { api, type AnalysisStatus, type ModelInfo, type ModelProgress } from "../api";
import { i18n, t } from "../i18n";
import { notifyLibraryChanged } from "./library";

export const analysisStatus = ref<AnalysisStatus | null>(null);
export const aiModels = ref<ModelInfo[]>([]);
/** Download progress by model id. */
export const modelProgress = ref<Record<string, ModelProgress>>({});

/** "Finding places", or a generic label for analyzers without their own. */
export function analysisTaskName(task: string) {
  const key = `analysis.tasks.${task}`;
  return i18n.global.te(key) ? t(key) : t("analysis.tasks.other");
}

/** One-line activity text for the sidebar (empty when there is nothing to say). */
export const analysisLabel = computed(() => {
  const status = analysisStatus.value;
  if (!status) return "";
  if (status.state === "running" && status.task) {
    const counter = status.total > 1 ? ` ${status.done}/${status.total}` : "";
    return `${analysisTaskName(status.task)}${counter}`;
  }
  if (status.pending > 0 && status.state === "paused") return t("analysis.paused", status.pending);
  if (status.pending > 0 && status.state === "on_battery") return t("analysis.onBattery", status.pending);
  return "";
});

let listening = false;

/** Follows the analysis engine; reloads grids when a run changed items. */
export async function watchAnalysis() {
  if (listening) return;
  listening = true;
  analysisStatus.value = await api.getAnalysisStatus();
  await listen<AnalysisStatus>("analysis_status", async (event) => {
    analysisStatus.value = event.payload;
    if (event.payload.state !== "running" && event.payload.changed > 0) {
      await notifyLibraryChanged();
    }
  });
  await listen<ModelProgress>("model_progress", (event) => {
    modelProgress.value = { ...modelProgress.value, [event.payload.id]: event.payload };
  });
}

export async function refreshModels() {
  aiModels.value = await api.listAiModels();
}

/** Downloads a model; rejects with the error message on failure or cancel. */
export async function downloadModel(modelId: string) {
  const download = api.downloadModel(modelId);
  await refreshModels();
  try {
    await download;
  } finally {
    const { [modelId]: _done, ...rest } = modelProgress.value;
    modelProgress.value = rest;
    await refreshModels();
  }
}

export async function cancelModelDownload(modelId: string) {
  await api.cancelModelDownload(modelId);
}

export async function deleteModel(modelId: string) {
  await api.deleteModel(modelId);
  await refreshModels();
}
