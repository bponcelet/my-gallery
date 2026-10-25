// Background analysis (place names, then on-device models) and AI models.
import { computed, ref } from "vue";
import { listen } from "@tauri-apps/api/event";
import { api, type AnalysisStatus, type ModelInfo, type ModelProgress } from "../api";
import { i18n, t } from "../i18n";
import { notifyLibraryChanged } from "./library";
import { refreshPeople } from "./people";

export const analysisStatus = ref<AnalysisStatus | null>(null);
/** Last analyzer whose results were updated (also during long runs). */
export const finishedAnalysis = ref<{ kind: string; at: number } | null>(null);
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
  // People are grouped regularly during a long face analysis.
  await listen<string>("analysis_finished", async (event) => {
    finishedAnalysis.value = { kind: event.payload, at: Date.now() };
    if (event.payload === "faces") await refreshPeople();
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
  // Shown at once: listing the models right away could run before the
  // backend registers the download.
  aiModels.value = aiModels.value.map((model) => (model.id === modelId ? { ...model, downloading: true } : model));
  try {
    await api.downloadModel(modelId);
  } finally {
    const { [modelId]: _done, ...rest } = modelProgress.value;
    modelProgress.value = rest;
    await refreshModels();
  }
}

/** Download state of a feature's models (e.g. `search`). */
export function featureModels(feature: string) {
  return computed(() => {
    const models = aiModels.value.filter((model) => model.feature === feature);
    const total = models.reduce((sum, model) => sum + model.size, 0);
    const done = models.reduce(
      (sum, model) => sum + (model.installed ? model.size : (modelProgress.value[model.id]?.done ?? 0)),
      0
    );
    return {
      models,
      total,
      done,
      installed: models.length > 0 && models.every((model) => model.installed),
      downloading: models.some((model) => model.downloading),
    };
  });
}

/** Downloads the missing models of a feature, one after the other. */
export async function downloadFeatureModels(feature: string) {
  await refreshModels();
  for (const model of aiModels.value.filter((m) => m.feature === feature && !m.installed && !m.downloading)) {
    await downloadModel(model.id);
  }
}

export async function cancelModelDownload(modelId: string) {
  await api.cancelModelDownload(modelId);
}

export async function deleteModel(modelId: string) {
  await api.deleteModel(modelId);
  await refreshModels();
}
