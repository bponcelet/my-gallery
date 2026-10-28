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

/** Clicking outside does not abandon the dialog while the library is read. */
function closeFromOutside() {
  if (state.summary || state.error) close();
}
</script>

<template>
  <div v-if="state.open" class="modal-backdrop" @click="closeFromOutside">
    <div class="modal-card photos-dialog" @click.stop>
      <h3>{{ $t("dialogs.photos.title") }}</h3>
      <p class="settings-path">{{ state.path }}</p>

      <p v-if="state.error" class="dialog-error">{{ state.error }}</p>
      <p v-else-if="!state.summary" class="settings-subtitle">{{ $t("dialogs.photos.reading") }}</p>
      <template v-else>
        <ul class="photos-summary">
          <li>{{ $t("dialogs.photos.counts", { photos: state.summary.photos, videos: state.summary.videos }) }}</li>
          <li v-if="state.summary.has_metadata">
            {{
              $t("dialogs.photos.details", {
                albums: state.summary.albums,
                favorites: state.summary.favorites,
                hidden: state.summary.hidden,
              })
            }}
          </li>
          <li v-if="state.summary.unavailable" class="photos-warning">
            {{ $t("dialogs.photos.icloudOnly", { n: state.summary.unavailable }) }}
          </li>
          <li v-if="state.summary.trashed">{{ $t("dialogs.photos.trashed", { n: state.summary.trashed }) }}</li>
          <li v-if="!state.summary.has_metadata" class="photos-warning">{{ $t("dialogs.photos.noCatalog") }}</li>
        </ul>

        <template v-if="state.summary.has_metadata">
          <label class="option">
            <input v-model="options.albums" type="checkbox" />
            {{ $t("dialogs.photos.albums") }}
          </label>
          <label class="option">
            <input v-model="options.include_hidden" type="checkbox" />
            {{ $t("dialogs.photos.hidden") }}
          </label>
        </template>
        <p class="settings-subtitle">
          {{ settings.copy_files_on_import ? $t("dialogs.photos.copied") : $t("dialogs.photos.referenced") }}
          {{ $t("dialogs.photos.note") }}
        </p>
        <p class="settings-subtitle">{{ $t("dialogs.photos.background") }}</p>
      </template>

      <div class="detail-actions dialog-actions">
        <button class="ghost" @click="close">{{ $t("common.cancel") }}</button>
        <button
          class="primary"
          :disabled="!state.summary || importCount === 0"
          @click="importApplePhotosLibrary({ ...options })"
        >
          {{ $t("dialogs.photos.import", { n: importCount }) }}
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
