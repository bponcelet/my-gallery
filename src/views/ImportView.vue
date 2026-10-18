<script setup lang="ts">
import { fileSrc } from "../api";
import { chooseApplePhotosLibrary, createAlbum } from "../composables/useActions";
import { useImport } from "../composables/useImport";
import { albums } from "../stores/library";
import { settings, updateSettings } from "../stores/settings";

const {
  selectedSource,
  newAssets,
  alreadyImported,
  scanTotals,
  isScanning,
  scanProgress,
  options,
  visibleNewItems,
  visibleImportedItems,
  selectedCount,
  allNewSelected,
  isImporting,
  importProgressLabel,
  renderMore,
  toggleImportSelection,
  toggleSelectAll,
  importSelected,
  openImportDialog,
} = useImport();

function onScroll(event: Event) {
  const el = event.target as HTMLElement;
  if (el.scrollHeight - el.scrollTop - el.clientHeight < 600) {
    renderMore();
  }
}

async function onAlbumChange(event: Event) {
  const value = (event.target as HTMLSelectElement).value;
  if (value === "new") {
    const album = await createAlbum();
    options.album_id = album?.id ?? null;
  } else {
    options.album_id = value ? Number(value) : null;
  }
}

/** Previews of formats the webview cannot render fall back to a label. */
function onPreviewError(event: Event) {
  (event.target as HTMLImageElement).style.visibility = "hidden";
}
</script>

<template>
  <div class="import-view grid-view">
    <header class="topbar">
      <div class="topbar-left">
        <div class="breadcrumb">Import</div>
        <div class="import-subtitle">Review and select the new photos to import.</div>
        <p v-if="isScanning" class="import-progress">
          Scanning files… {{ scanProgress > 0 ? `${scanProgress} found` : "" }}
        </p>
        <p v-if="importProgressLabel" class="import-progress">{{ importProgressLabel }}</p>
      </div>
      <div class="topbar-center"></div>
      <div class="topbar-right">
        <button class="ghost" :disabled="isImporting" @click="openImportDialog">Choose Another Folder</button>
        <button class="ghost" :disabled="isImporting" @click="chooseApplePhotosLibrary">From Apple Photos…</button>
        <button class="ghost" :disabled="isImporting || newAssets.length === 0" @click="importSelected(true)">
          Import All New Items
        </button>
        <button class="primary" :disabled="isImporting || selectedCount === 0" @click="importSelected(false)">
          Import Selected ({{ selectedCount }})
        </button>
      </div>
    </header>
    <div class="import-scroll" @scroll.passive="onScroll">
      <div class="import-body">
        <aside class="import-sidebar">
          <div class="import-panel">
            <div class="panel-title">Summary</div>
            <div class="summary-row"><span>Source</span><span class="summary-source">{{ selectedSource || "None" }}</span></div>
            <div class="summary-row"><span>Files scanned</span><span>{{ scanTotals.files_scanned }}</span></div>
            <div class="summary-row"><span>New items</span><span>{{ scanTotals.new_assets }}</span></div>
            <div class="summary-row"><span>Already imported</span><span>{{ scanTotals.already_imported }}</span></div>
          </div>
          <div class="import-panel">
            <div class="panel-title">Options</div>
            <label class="option-field">
              <span>Import to</span>
              <select class="detail-select" :value="options.album_id ?? ''" @change="onAlbumChange">
                <option value="">Library only</option>
                <option v-for="album in albums" :key="album.id" :value="album.id">{{ album.name }}</option>
                <option value="new">New Album…</option>
              </select>
            </label>
            <label class="option">
              <input v-model="options.albums_from_folders" type="checkbox" />
              Keep folder organization (an album per folder)
            </label>
            <label class="option">
              <input
                type="checkbox"
                :checked="settings.copy_files_on_import"
                @change="updateSettings({ copy_files_on_import: ($event.target as HTMLInputElement).checked })"
              />
              Copy items to the library
            </label>
            <p v-if="!settings.copy_files_on_import" class="settings-subtitle">
              Files stay where they are. Moving or deleting them will break the library.
            </p>
          </div>
        </aside>
        <div class="import-content">
          <div class="import-section">
            <div class="section-header">
              <h3>New Items ({{ newAssets.length }})</h3>
              <button v-if="newAssets.length > 0" class="ghost" @click="toggleSelectAll">
                {{ allNewSelected ? "Deselect All" : "Select All" }}
              </button>
            </div>
            <div class="import-grid">
              <div
                v-for="(item, index) in visibleNewItems"
                :key="item.source_path"
                class="import-card"
                :title="item.file_name"
                @click="toggleImportSelection(index)"
              >
                <div class="import-thumb">
                  <video
                    v-if="item.media_type === 'video'"
                    class="import-image"
                    :src="fileSrc(item.preview_path)"
                    preload="metadata"
                    muted
                  ></video>
                  <img
                    v-else
                    class="import-image"
                    :src="fileSrc(item.preview_path)"
                    :alt="item.file_name"
                    loading="lazy"
                    decoding="async"
                    @error="onPreviewError"
                  />
                  <span class="import-format">{{ item.file_name.split(".").pop()?.toUpperCase() }}</span>
                  <span class="check" :class="{ selected: item.selected }"></span>
                </div>
              </div>
            </div>
          </div>
          <div class="import-section muted">
            <div class="section-header">
              <h3>Already Imported ({{ alreadyImported.length }})</h3>
            </div>
            <div class="import-grid">
              <div v-for="item in visibleImportedItems" :key="item.source_path" class="import-card imported">
                <div class="import-thumb">
                  <img
                    class="import-image"
                    :src="fileSrc(item.preview_path)"
                    :alt="item.file_name"
                    loading="lazy"
                    decoding="async"
                    @error="onPreviewError"
                  />
                  <span class="import-format">{{ item.file_name.split(".").pop()?.toUpperCase() }}</span>
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.import-scroll {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  margin: 0 -28px -24px;
  padding: 0 28px 24px;
}

.option-field {
  display: flex;
  flex-direction: column;
  gap: 6px;
  font-size: 13px;
  color: #4b5563;
}

.summary-source {
  max-width: 130px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.import-thumb {
  background: #e2e8f0;
}

.import-format {
  position: absolute;
  right: 8px;
  bottom: 8px;
  z-index: -0;
  font-size: 10px;
  font-weight: 700;
  color: #475569;
  background: rgba(255, 255, 255, 0.85);
  padding: 2px 6px;
  border-radius: 6px;
}
</style>
