<script setup lang="ts">
import { computed, reactive } from "vue";
import { dialogs, importApplePhotosLibrary } from "../composables/useActions";
import { settings } from "../stores/settings";

const options = reactive({ include_hidden: true, albums: true });
const state = dialogs.photosLibrary;

const importCount = computed(() => {
  const summary = state.summary;
  if (!summary) return 0;
  // Hidden items are counted in photos/videos; drop them when excluded.
  return summary.photos + summary.videos - (options.include_hidden ? 0 : summary.hidden);
});

function close() {
  state.open = false;
}
</script>

<template>
  <div v-if="state.open" class="modal-backdrop" @click="close">
    <div class="modal-card photos-dialog" @click.stop>
      <h3>Import from Apple Photos</h3>
      <p class="settings-path">{{ state.path }}</p>

      <p v-if="state.error" class="dialog-error">{{ state.error }}</p>
      <p v-else-if="!state.summary" class="settings-subtitle">Reading the library…</p>
      <template v-else>
        <ul class="photos-summary">
          <li><strong>{{ state.summary.photos }}</strong> photos and <strong>{{ state.summary.videos }}</strong> videos</li>
          <li v-if="state.summary.has_metadata">
            {{ state.summary.albums }} albums · {{ state.summary.favorites }} favorites · {{ state.summary.hidden }} hidden
          </li>
          <li v-if="state.summary.unavailable" class="photos-warning">
            {{ state.summary.unavailable }} items are only in iCloud and will be skipped. To include them, choose
            “Download Originals to this Mac” in Photos settings on the Mac first.
          </li>
          <li v-if="state.summary.trashed">{{ state.summary.trashed }} items in Recently Deleted are skipped.</li>
          <li v-if="!state.summary.has_metadata" class="photos-warning">
            The catalog of this library could not be read: files are imported without albums, favorites or dates from
            Photos.
          </li>
        </ul>

        <template v-if="state.summary.has_metadata">
          <label class="option">
            <input v-model="options.albums" type="checkbox" />
            Recreate albums (albums in folders become “Folder / Album”)
          </label>
          <label class="option">
            <input v-model="options.include_hidden" type="checkbox" />
            Import hidden items (they stay hidden)
          </label>
        </template>
        <p class="settings-subtitle">
          Originals are {{ settings.copy_files_on_import ? "copied into your library" : "referenced where they are" }}.
          Edits made in Photos are not imported, and items already in your library are not copied again. The Photos
          library itself is not modified.
        </p>
      </template>

      <div class="detail-actions dialog-actions">
        <button class="ghost" @click="close">Cancel</button>
        <button
          class="primary"
          :disabled="!state.summary || importCount === 0"
          @click="importApplePhotosLibrary({ ...options })"
        >
          Import {{ importCount }} Items
        </button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.photos-dialog {
  width: min(520px, 92vw);
}

h3 {
  margin: 0;
}

.photos-summary {
  margin: 0;
  padding-left: 18px;
  display: flex;
  flex-direction: column;
  gap: 6px;
  font-size: 13px;
  color: #374151;
}

.photos-warning {
  color: #92400e;
}

.dialog-error {
  margin: 0;
  color: #b91c1c;
  font-size: 13px;
}

.dialog-actions {
  justify-content: flex-end;
}
</style>
