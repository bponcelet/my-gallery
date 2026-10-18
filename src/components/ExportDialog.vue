<script setup lang="ts">
import { reactive, watch } from "vue";
import { open } from "@tauri-apps/plugin-dialog";
import type { ExportOptions } from "../api";
import { dialogs, exportAssets } from "../composables/useActions";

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
  const destination = await open({ directory: true, multiple: false, title: "Export to folder" });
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
        {{ dialogs.exportAssets.original ? "Export Unmodified Original" : "Export" }}
        {{ dialogs.exportAssets.ids.length }} item{{ dialogs.exportAssets.ids.length === 1 ? "" : "s" }}
      </h3>
      <template v-if="!dialogs.exportAssets.original">
        <label class="field">
          <span>Format</span>
          <select v-model="form.format" class="detail-select">
            <option value="jpeg">JPEG</option>
            <option value="png">PNG</option>
          </select>
        </label>
        <label v-if="form.format === 'jpeg'" class="field">
          <span>Quality</span>
          <select v-model.number="form.quality" class="detail-select">
            <option :value="95">Maximum</option>
            <option :value="90">High</option>
            <option :value="80">Medium</option>
            <option :value="65">Low</option>
          </select>
        </label>
        <label class="field">
          <span>Size</span>
          <select v-model="form.size" class="detail-select">
            <option value="full">Full Size</option>
            <option value="2048">Large (2048 px)</option>
            <option value="1024">Medium (1024 px)</option>
            <option value="640">Small (640 px)</option>
          </select>
        </label>
        <p class="settings-subtitle">Videos and formats that cannot be rendered are exported as originals.</p>
      </template>
      <label class="field">
        <span>File Name</span>
        <select v-model="form.naming" class="detail-select">
          <option value="original">Use File Name</option>
          <option value="title">Use Title</option>
          <option value="sequential">Sequential</option>
        </select>
      </label>
      <label v-if="form.naming === 'sequential'" class="field">
        <span>Prefix</span>
        <input v-model="form.prefix" class="detail-select" />
      </label>
      <label class="field">
        <span>Subfolders</span>
        <select v-model="form.subfolders" class="detail-select">
          <option value="none">None</option>
          <option value="by_month">Year / Month</option>
        </select>
      </label>
      <div class="detail-actions dialog-actions">
        <button class="ghost" @click="close">Cancel</button>
        <button class="primary" @click="chooseFolderAndExport">Export…</button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.field {
  display: grid;
  grid-template-columns: 110px 1fr;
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
