<script setup lang="ts">
import { computed, nextTick, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import AdjustDateDialog from "./AdjustDateDialog.vue";
import ExportDialog from "./ExportDialog.vue";
import PhotosLibraryDialog from "./PhotosLibraryDialog.vue";
import ShareDialog from "./ShareDialog.vue";
import {
  activeTask,
  addToAlbum,
  closePrompt,
  createAlbum,
  dialogs,
  notice,
  showNotice,
} from "../composables/useActions";
import { albums } from "../stores/library";

const { t } = useI18n();

const promptInput = ref<HTMLInputElement | null>(null);
watch(
  () => dialogs.prompt.open,
  async (open) => {
    if (open) {
      await nextTick();
      promptInput.value?.select();
    }
  }
);

const pickedAlbum = ref<number | null>(null);

async function confirmAlbum() {
  if (pickedAlbum.value === null) return;
  const added = await addToAlbum(pickedAlbum.value, dialogs.albumPicker.ids);
  dialogs.albumPicker.open = false;
  showNotice(t("dialogs.addedToAlbum", added));
}

async function createAndPick() {
  const created = await createAlbum();
  if (created) pickedAlbum.value = created.id;
}

const shortcuts = computed<Array<[string, string]>>(() => [
  [t("dialogs.shortcuts.import"), "Ctrl/⌘ Shift I"],
  [t("dialogs.shortcuts.export"), "Ctrl/⌘ Shift E"],
  [t("dialogs.shortcuts.newAlbum"), "Ctrl/⌘ N"],
  [t("dialogs.shortcuts.find"), "Ctrl/⌘ F"],
  [t("dialogs.shortcuts.selectAll"), "Ctrl/⌘ A"],
  [t("dialogs.shortcuts.open"), t("dialogs.keys.openKeys")],
  [t("dialogs.shortcuts.move"), t("dialogs.keys.moveKeys")],
  [t("dialogs.shortcuts.favorite"), "."],
  [t("dialogs.shortcuts.rotate"), "Ctrl/⌘ R / Ctrl/⌘ Alt R"],
  [t("dialogs.shortcuts.hide"), "Ctrl/⌘ L"],
  [t("dialogs.shortcuts.delete"), t("dialogs.keys.deleteKeys")],
  [t("dialogs.shortcuts.info"), "Ctrl/⌘ I"],
  [t("dialogs.shortcuts.back"), "Esc"],
  [t("dialogs.shortcuts.zoom"), "Ctrl/⌘ = / Ctrl/⌘ −"],
  [t("dialogs.shortcuts.settings"), "Ctrl/⌘ ,"],
]);
</script>

<template>
  <div v-if="dialogs.prompt.open" class="modal-backdrop" @click="closePrompt(null)">
    <form class="modal-card" @click.stop @submit.prevent="closePrompt(dialogs.prompt.value)">
      <h3 class="dialog-title">{{ dialogs.prompt.title }}</h3>
      <input
        ref="promptInput"
        v-model="dialogs.prompt.value"
        :type="dialogs.prompt.inputType"
        class="detail-select"
        @keydown.escape="closePrompt(null)"
      />
      <div class="detail-actions dialog-actions">
        <button type="button" class="ghost" @click="closePrompt(null)">{{ $t("common.cancel") }}</button>
        <button type="submit" class="primary">{{ dialogs.prompt.confirmLabel }}</button>
      </div>
    </form>
  </div>

  <div v-if="dialogs.albumPicker.open" class="modal-backdrop" @click="dialogs.albumPicker.open = false">
    <div class="modal-card" @click.stop>
      <h3 class="dialog-title">{{ $t("dialogs.addToAlbum") }}</h3>
      <p class="settings-subtitle">{{ $t("common.selected", { n: dialogs.albumPicker.ids.length }) }}</p>
      <select v-model.number="pickedAlbum" class="detail-select">
        <option :value="null" disabled>{{ $t("dialogs.selectAlbum") }}</option>
        <option v-for="album in albums" :key="album.id" :value="album.id">{{ album.name }}</option>
      </select>
      <div class="detail-actions dialog-actions">
        <button class="ghost" @click="createAndPick">{{ $t("dialogs.newAlbumEllipsis") }}</button>
        <button class="ghost" @click="dialogs.albumPicker.open = false">{{ $t("common.cancel") }}</button>
        <button class="primary" :disabled="pickedAlbum === null" @click="confirmAlbum">{{ $t("common.add") }}</button>
      </div>
    </div>
  </div>

  <div v-if="dialogs.shortcuts" class="modal-backdrop" @click="dialogs.shortcuts = false">
    <div class="modal-card shortcuts" @click.stop>
      <h3 class="dialog-title">{{ $t("dialogs.shortcutsTitle") }}</h3>
      <table>
        <tr v-for="[action, keys] in shortcuts" :key="action">
          <td>{{ action }}</td>
          <td><kbd>{{ keys }}</kbd></td>
        </tr>
      </table>
      <div class="detail-actions dialog-actions">
        <button class="primary" @click="dialogs.shortcuts = false">{{ $t("common.close") }}</button>
      </div>
    </div>
  </div>

  <ExportDialog />
  <ShareDialog />
  <AdjustDateDialog />
  <PhotosLibraryDialog />

  <div v-if="activeTask || notice" class="status-toast" role="status">
    <template v-if="activeTask">
      <strong>{{ activeTask.label }}…</strong>
      <span v-if="activeTask.total">{{ activeTask.done }} / {{ activeTask.total }}</span>
      <progress v-if="activeTask.total" :value="activeTask.done" :max="activeTask.total"></progress>
    </template>
    <span v-else>{{ notice }}</span>
  </div>
</template>

<style scoped>
.dialog-title {
  margin: 0;
}

.dialog-actions {
  justify-content: flex-end;
}

.shortcuts {
  width: min(560px, 92vw);
}

.shortcuts table {
  width: 100%;
  border-collapse: collapse;
  font-size: 13px;
}

.shortcuts td {
  padding: 6px 4px;
  border-bottom: 1px solid #f1f5f9;
}

.shortcuts td:last-child {
  text-align: right;
}

kbd {
  font-family: inherit;
  font-size: 12px;
  background: #f1f5f9;
  border: 1px solid #e2e8f0;
  border-radius: 6px;
  padding: 2px 6px;
}

.status-toast {
  position: fixed;
  right: 20px;
  bottom: 20px;
  z-index: 70;
  display: flex;
  flex-direction: column;
  gap: 6px;
  max-width: 420px;
  padding: 12px 16px;
  border-radius: 12px;
  background: #0f172a;
  color: #e2e8f0;
  font-size: 13px;
  box-shadow: 0 16px 32px rgba(15, 23, 42, 0.3);
}

.status-toast progress {
  width: 100%;
}
</style>
