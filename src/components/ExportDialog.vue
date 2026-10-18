<script setup lang="ts">
import { reactive, watch } from "vue";
import { useI18n } from "vue-i18n";
import { open } from "@tauri-apps/plugin-dialog";
import type { ExportOptions } from "../api";
import { dialogs, exportAssets } from "../composables/useActions";

const { t } = useI18n();
const STORAGE_KEY = "mygallery.export-options";

type Form = {
  format: "jpeg" | "png";
  size: "full" | "2048" | "1024" | "640";
  quality: number;
  naming: "original" | "title" | "sequential";
  prefix: string;
  subfolders: "none" | "by_month";
};

const defaults: Form = {
  format: "jpeg",
  size: "full",
  quality: 90,
  naming: "original",
  prefix: "Photo-",
  subfolders: "none",
};

function loadForm(): Form {
  try {
    return { ...defaults, ...JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "{}") };
  } catch {
    return { ...defaults };
  }
}

const form = reactive<Form>(loadForm());
watch(form, (value) => {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(value));
  } catch {
    // Remembering options is a convenience only.
  }
});

function close() {
  dialogs.exportAssets.open = false;
}

async function chooseFolderAndExport() {
  const destination = await open({ directory: true, multiple: false, title: t("dialogs.export.pickFolder") });
  if (!destination || Array.isArray(destination)) return;
  const original = dialogs.exportAssets.original;
  const options: ExportOptions = {
    destination,
    kind: original ? "original" : "current",
    format: form.format,
    max_edge: original || form.size === "full" ? null : Number(form.size),
    quality: form.quality,
    naming:
      form.naming === "sequential"
        ? { kind: "sequential", prefix: form.prefix }
        : { kind: form.naming },
    subfolders: form.subfolders,
  };
  const ids = [...dialogs.exportAssets.ids];
  close();
  await exportAssets(ids, options).catch(() => undefined);
}
</script>

<template>
  <div v-if="dialogs.exportAssets.open" class="modal-backdrop" @click="close">
    <div class="modal-card export-dialog" @click.stop>
      <h3>
        {{
          dialogs.exportAssets.original
            ? $t("dialogs.export.titleOriginal", dialogs.exportAssets.ids.length)
            : $t("dialogs.export.title", dialogs.exportAssets.ids.length)
        }}
      </h3>
      <template v-if="!dialogs.exportAssets.original">
        <label class="field">
          <span>{{ $t("dialogs.export.format") }}</span>
          <select v-model="form.format" class="detail-select">
            <option value="jpeg">JPEG</option>
            <option value="png">PNG</option>
          </select>
        </label>
        <label v-if="form.format === 'jpeg'" class="field">
          <span>{{ $t("dialogs.export.quality") }}</span>
          <select v-model.number="form.quality" class="detail-select">
            <option :value="95">{{ $t("dialogs.export.qualities.maximum") }}</option>
            <option :value="90">{{ $t("dialogs.export.qualities.high") }}</option>
            <option :value="80">{{ $t("dialogs.export.qualities.medium") }}</option>
            <option :value="65">{{ $t("dialogs.export.qualities.low") }}</option>
          </select>
        </label>
        <label class="field">
          <span>{{ $t("dialogs.export.size") }}</span>
          <select v-model="form.size" class="detail-select">
            <option value="full">{{ $t("dialogs.export.sizes.full") }}</option>
            <option value="2048">{{ $t("dialogs.export.sizes.large") }}</option>
            <option value="1024">{{ $t("dialogs.export.sizes.medium") }}</option>
            <option value="640">{{ $t("dialogs.export.sizes.small") }}</option>
          </select>
        </label>
        <p class="settings-subtitle">{{ $t("dialogs.export.originalsNote") }}</p>
      </template>
      <label class="field">
        <span>{{ $t("dialogs.export.fileName") }}</span>
        <select v-model="form.naming" class="detail-select">
          <option value="original">{{ $t("dialogs.export.names.original") }}</option>
          <option value="title">{{ $t("dialogs.export.names.title") }}</option>
          <option value="sequential">{{ $t("dialogs.export.names.sequential") }}</option>
        </select>
      </label>
      <label v-if="form.naming === 'sequential'" class="field">
        <span>{{ $t("dialogs.export.prefix") }}</span>
        <input v-model="form.prefix" class="detail-select" />
      </label>
      <label class="field">
        <span>{{ $t("dialogs.export.subfolders") }}</span>
        <select v-model="form.subfolders" class="detail-select">
          <option value="none">{{ $t("dialogs.export.folders.none") }}</option>
          <option value="by_month">{{ $t("dialogs.export.folders.byMonth") }}</option>
        </select>
      </label>
      <div class="detail-actions dialog-actions">
        <button class="ghost" @click="close">{{ $t("common.cancel") }}</button>
        <button class="primary" @click="chooseFolderAndExport">{{ $t("common.exportEllipsis") }}</button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.field {
  display: grid;
  grid-template-columns: 130px 1fr;
  align-items: center;
  gap: 10px;
  font-size: 13px;
  color: #374151;
}

.dialog-actions {
  justify-content: flex-end;
}

h3 {
  margin: 0 0 4px;
}
</style>
