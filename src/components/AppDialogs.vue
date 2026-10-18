<script setup lang="ts">
import { nextTick, ref, watch } from "vue";
import AdjustDateDialog from "./AdjustDateDialog.vue";
import ExportDialog from "./ExportDialog.vue";
import PhotosLibraryDialog from "./PhotosLibraryDialog.vue";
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
  showNotice(`Added ${added} item${added === 1 ? "" : "s"} to the album.`);
}

async function createAndPick() {
  const created = await createAlbum();
  if (created) pickedAlbum.value = created.id;
}

const shortcuts: Array<[string, string]> = [
  ["Import…", "Ctrl/⌘ Shift I"],
  ["Export…", "Ctrl/⌘ Shift E"],
  ["New Album", "Ctrl/⌘ N"],
  ["Find", "Ctrl/⌘ F"],
  ["Select All", "Ctrl/⌘ A"],
  ["Open selected item", "Enter or Space"],
  ["Move selection / previous–next item", "Arrow keys"],
  ["Favorite / Unfavorite", "."],
  ["Rotate Clockwise / Counterclockwise", "Ctrl/⌘ R / Ctrl/⌘ Alt R"],
  ["Hide", "Ctrl/⌘ L"],
  ["Delete (to Recently Deleted)", "Delete or Backspace"],
  ["Show Info in viewer", "Ctrl/⌘ I"],
  ["Back to grid", "Esc"],
  ["Zoom In / Out", "Ctrl/⌘ = / Ctrl/⌘ −"],
  ["Preferences", "Ctrl/⌘ ,"],
];
</script>

<template>
  <div v-if="dialogs.prompt.open" class="modal-backdrop" @click="closePrompt(null)">
    <form class="modal-card" @click.stop @submit.prevent="closePrompt(dialogs.prompt.value)">
      <h3 class="dialog-title">{{ dialogs.prompt.title }}</h3>
      <input
        ref="promptInput"
        v-model="dialogs.prompt.value"
        class="detail-select"
        @keydown.escape="closePrompt(null)"
      />
      <div class="detail-actions dialog-actions">
        <button type="button" class="ghost" @click="closePrompt(null)">Cancel</button>
        <button type="submit" class="primary">{{ dialogs.prompt.confirmLabel }}</button>
      </div>
    </form>
  </div>

  <div v-if="dialogs.albumPicker.open" class="modal-backdrop" @click="dialogs.albumPicker.open = false">
    <div class="modal-card" @click.stop>
      <h3 class="dialog-title">Add to Album</h3>
      <p class="settings-subtitle">{{ dialogs.albumPicker.ids.length }} selected</p>
      <select v-model.number="pickedAlbum" class="detail-select">
        <option :value="null" disabled>Select an album</option>
        <option v-for="album in albums" :key="album.id" :value="album.id">{{ album.name }}</option>
      </select>
      <div class="detail-actions dialog-actions">
        <button class="ghost" @click="createAndPick">New Album…</button>
        <button class="ghost" @click="dialogs.albumPicker.open = false">Cancel</button>
        <button class="primary" :disabled="pickedAlbum === null" @click="confirmAlbum">Add</button>
      </div>
    </div>
  </div>

  <div v-if="dialogs.shortcuts" class="modal-backdrop" @click="dialogs.shortcuts = false">
    <div class="modal-card shortcuts" @click.stop>
      <h3 class="dialog-title">Keyboard Shortcuts</h3>
      <table>
        <tr v-for="[action, keys] in shortcuts" :key="action">
          <td>{{ action }}</td>
          <td><kbd>{{ keys }}</kbd></td>
        </tr>
      </table>
      <div class="detail-actions dialog-actions">
        <button class="primary" @click="dialogs.shortcuts = false">Close</button>
      </div>
    </div>
  </div>

  <ExportDialog />
  <PhotosLibraryDialog />
  <AdjustDateDialog />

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
  width: min(520px, 92vw);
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
