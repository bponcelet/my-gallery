<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { api } from "../api";
import { adjustDates, dialogs } from "../composables/useActions";
import { formatDate, fromLocalInputValue, toLocalInputValue } from "../format";
import { requireLibraryPath } from "../stores/library";

const original = ref<string | null>(null);
const value = ref("");
const error = ref("");
const count = computed(() => dialogs.adjustDate.ids.length);

watch(
  () => dialogs.adjustDate.open,
  async (open) => {
    if (!open) return;
    error.value = "";
    const first = await api.getAsset(requireLibraryPath(), dialogs.adjustDate.ids[0]);
    original.value = first?.captured_at ?? first?.imported_at ?? null;
    value.value = toLocalInputValue(original.value);
  }
);

function close() {
  dialogs.adjustDate.open = false;
}

/** One item gets the new date; several are shifted by the same amount, like Photos. */
async function apply() {
  const next = fromLocalInputValue(value.value);
  if (!next) {
    error.value = "Enter a valid date and time.";
    return;
  }
  const ids = [...dialogs.adjustDate.ids];
  const previous = original.value ? new Date(original.value).getTime() : NaN;
  if (ids.length === 1 || Number.isNaN(previous)) {
    await adjustDates(ids, { kind: "set", value: next });
  } else {
    const seconds = Math.round((new Date(next).getTime() - previous) / 1000);
    await adjustDates(ids, { kind: "shift", seconds });
  }
  close();
}
</script>

<template>
  <div v-if="dialogs.adjustDate.open" class="modal-backdrop" @click="close">
    <div class="modal-card" @click.stop>
      <h3>Adjust Date and Time</h3>
      <p class="settings-subtitle">
        Original: {{ original ? formatDate(original) : "Unknown" }}
      </p>
      <input v-model="value" type="datetime-local" step="1" class="detail-select" />
      <p v-if="count > 1" class="settings-subtitle">
        The first of the {{ count }} selected items gets this date; the others are shifted by the same amount.
      </p>
      <p v-if="error" class="dialog-error">{{ error }}</p>
      <div class="detail-actions dialog-actions">
        <button class="ghost" @click="close">Cancel</button>
        <button class="primary" @click="apply">Adjust</button>
      </div>
    </div>
  </div>
</template>

<style scoped>
h3 {
  margin: 0;
}

.dialog-actions {
  justify-content: flex-end;
}

.dialog-error {
  margin: 0;
  color: #b91c1c;
  font-size: 13px;
}
</style>
