<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { api, fileSrc } from "../api";
import { showNotice } from "../composables/useActions";
import { requireLibraryPath } from "../stores/library";
import { closeShare, exportToDrive, MAX_MESSAGE_ITEMS, shareRequest, shareToMessaging } from "../stores/sharing";

/** With a suggestion: only photos where a member of its group appears. */
const onlyMembers = ref(true);
const ids = ref<number[]>([]);
const previews = ref<Array<{ id: number; src: string }>>([]);
const busy = ref(false);

const groupId = computed(() => (shareRequest.suggestion && onlyMembers.value ? shareRequest.suggestion.group_id : null));
const tooMany = computed(() => ids.value.length > MAX_MESSAGE_ITEMS);

watch(
  () => [shareRequest.open, shareRequest.ids, groupId.value] as const,
  async ([open]) => {
    if (!open) return;
    // Hidden photos are never shared (checked again by the backend).
    ids.value = await api.shareableAssets(requireLibraryPath(), shareRequest.ids, groupId.value);
    const shown = await Promise.all(ids.value.slice(0, 18).map((id) => api.getAsset(requireLibraryPath(), id)));
    previews.value = shown
      .filter((asset) => asset?.thumb_path)
      .map((asset) => ({ id: asset!.id, src: fileSrc(asset!.thumb_path!, asset!.thumb_version) }));
  },
  { immediate: true }
);

watch(
  () => shareRequest.open,
  (open) => open && (onlyMembers.value = true)
);

async function run(action: () => Promise<void>) {
  busy.value = true;
  try {
    closeShare();
    await action();
  } catch (error) {
    showNotice(String(error));
  } finally {
    busy.value = false;
  }
}

function toMessaging() {
  // Prepared files match the suggestion as offered (members only).
  const usePrepared = onlyMembers.value;
  void run(() => shareToMessaging(ids.value, shareRequest.title, shareRequest.suggestion, usePrepared));
}

function toDrive() {
  void run(() => exportToDrive(ids.value, shareRequest.title, shareRequest.subtitle, shareRequest.suggestion));
}
</script>

<template>
  <div v-if="shareRequest.open" class="modal-backdrop" @click="closeShare">
    <div class="modal-card share-card" @click.stop>
      <h3 class="dialog-title">{{ $t("share.title", { title: shareRequest.title }) }}</h3>
      <p class="share-subtitle">
        {{ $t("common.items", ids.length) }}<template v-if="shareRequest.subtitle"> · {{ shareRequest.subtitle }}</template>
      </p>
      <label v-if="shareRequest.suggestion" class="option">
        <input v-model="onlyMembers" type="checkbox" />
        {{ $t("share.onlyMembers", { group: shareRequest.suggestion.group_name }) }}
      </label>
      <div class="share-previews">
        <img v-for="preview in previews" :key="preview.id" :src="preview.src" alt="" />
        <span v-if="ids.length > previews.length" class="share-more">+{{ ids.length - previews.length }}</span>
      </div>
      <p class="share-note">{{ $t("share.note") }}</p>
      <div class="share-actions">
        <div class="share-option">
          <button class="primary" :disabled="busy || ids.length === 0 || tooMany" @click="toMessaging">
            {{ $t("share.toMessaging") }}
          </button>
          <span>{{ tooMany ? $t("share.tooMany", { n: MAX_MESSAGE_ITEMS }) : $t("share.toMessagingHelp") }}</span>
        </div>
        <div class="share-option">
          <button class="ghost" :disabled="busy || ids.length === 0" @click="toDrive">{{ $t("share.toDrive") }}</button>
          <span>{{ $t("share.toDriveHelp") }}</span>
        </div>
      </div>
      <div class="detail-actions dialog-actions">
        <button class="ghost" @click="closeShare">{{ $t("common.cancel") }}</button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.share-card {
  width: min(560px, 92vw);
}

.share-subtitle,
.share-note {
  margin: 0 0 10px;
  font-size: 13px;
  color: #6b7280;
}

.share-previews {
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
  margin: 10px 0;
  align-items: center;
}

.share-previews img {
  width: 56px;
  height: 56px;
  object-fit: cover;
  border-radius: 4px;
}

.share-more {
  font-size: 13px;
  color: #6b7280;
  padding: 0 6px;
}

.share-actions {
  display: flex;
  flex-direction: column;
  gap: 10px;
  margin: 12px 0;
}

.share-option {
  display: flex;
  align-items: center;
  gap: 10px;
  font-size: 12px;
  color: #6b7280;
}

.share-option button {
  min-width: 190px;
}
</style>
