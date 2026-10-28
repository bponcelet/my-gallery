// User preferences, persisted by the backend in the app config file.
import { ref } from "vue";
import { api, type Settings } from "../api";
import { applyLanguage } from "../i18n";

export const MIN_TILE_SIZE = 80;
export const MAX_TILE_SIZE = 400;

export const settings = ref<Settings>({
  copy_files_on_import: true,
  deleted_retention_days: 30,
  newest_first: false,
  square_thumbnails: false,
  tile_size: 170,
  autoplay_videos: false,
  language: "system",
  analysis_paused: false,
  analyze_on_battery: false,
  content_search: false,
  people: false,
  local_originals_gb: 0,
});

export async function loadSettings() {
  settings.value = await api.getSettings();
  applyLanguage(settings.value.language);
}

export async function updateSettings(patch: Partial<Settings>) {
  // Apply immediately for a responsive UI, then store what the backend kept.
  settings.value = { ...settings.value, ...patch };
  settings.value = await api.updateSettings(settings.value);
  applyLanguage(settings.value.language);
}

export function zoomBy(step: number) {
  const next = Math.min(MAX_TILE_SIZE, Math.max(MIN_TILE_SIZE, settings.value.tile_size + step));
  return updateSettings({ tile_size: next });
}
