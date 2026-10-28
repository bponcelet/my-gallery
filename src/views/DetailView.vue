<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useRoute, useRouter } from "vue-router";
import InfoPanel from "../components/InfoPanel.vue";
import { api, fileSrc, type AssetNeighbors, type AssetSummary } from "../api";
import {
  deleteAssets,
  openExport,
  restoreAssets,
  rotate,
  setHidden,
  toggleFavorite,
} from "../composables/useActions";
import { t } from "../i18n";
import { libraryPath, libraryVersion } from "../stores/library";
import { browseQuery, browseReturnPath, setSelection } from "../stores/selection";
import { settings } from "../stores/settings";

const route = useRoute();
const router = useRouter();

const assetId = computed(() => Number(route.params.id));
const asset = ref<AssetSummary | null>(null);
const neighbors = ref<AssetNeighbors>({ index: null, previous: null, next: null });
const total = ref<number | null>(null);
const isLoading = ref(true);
/** Source of the video element; offloaded videos are fetched first. */
const videoSrc = ref<string | null>(null);
/** Image shown, when fetched first (an offloaded item without a preview). */
const fetchedDisplay = ref<string | null>(null);
const mediaError = ref<string | null>(null);
const previewFailed = ref(false);
const showInfo = ref(true);
const stage = ref<HTMLElement | null>(null);
const stageSize = ref({ width: 0, height: 0 });
let loadToken = 0;
let resizeObserver: ResizeObserver | null = null;

async function load() {
  const path = libraryPath.value;
  if (!path || Number.isNaN(assetId.value)) return;
  const token = ++loadToken;
  const [loaded, around, count] = await Promise.all([
    api.getAsset(path, assetId.value),
    api.getAssetNeighbors(path, browseQuery.value, assetId.value),
    api.countAssets(path, browseQuery.value),
  ]);
  if (token !== loadToken) return;
  if (asset.value?.id !== loaded?.id) previewFailed.value = false;
  asset.value = loaded;
  neighbors.value = around;
  void prepareVideo(loaded);
  void prepareImage(loaded);
  total.value = count;
  isLoading.value = false;
  setSelection(loaded ? [loaded.id] : []);
}

async function prepareVideo(loaded: AssetSummary | null) {
  mediaError.value = null;
  if (!loaded || loaded.media_type !== "video") {
    videoSrc.value = null;
    return;
  }
  if (!loaded.offloaded) {
    videoSrc.value = fileSrc(loaded.original_path);
    return;
  }
  videoSrc.value = null;
  try {
    const path = await api.fetchOriginal(libraryPath.value ?? "", loaded.id);
    if (asset.value?.id === loaded.id) videoSrc.value = fileSrc(path);
  } catch (error) {
    if (asset.value?.id === loaded.id) mediaError.value = String(error);
  }
}

async function prepareImage(loaded: AssetSummary | null) {
  fetchedDisplay.value = null;
  if (!loaded || loaded.media_type === "video" || loaded.display_ready) return;
  try {
    const path = await api.prepareDisplay(libraryPath.value ?? "", loaded.id);
    if (asset.value?.id === loaded.id) fetchedDisplay.value = path;
  } catch (error) {
    if (asset.value?.id === loaded.id) mediaError.value = String(error);
  }
}

/** The image to show: the thumbnail until a fetched image arrives. */
const imageSrc = computed(() => {
  const loaded = asset.value;
  if (!loaded) return undefined;
  if (loaded.display_ready) return fileSrc(loaded.display_path);
  if (fetchedDisplay.value) return fileSrc(fetchedDisplay.value);
  return loaded.thumb_path ? fileSrc(loaded.thumb_path, loaded.thumb_version) : undefined;
});

const heading = computed(() => asset.value?.title || asset.value?.file_name || "");
const position = computed(() =>
  neighbors.value.index !== null && total.value
    ? t("detail.position", { index: neighbors.value.index + 1, total: total.value })
    : ""
);

/** Rotation is applied on display; sideways images swap the fit box. */
const mediaStyle = computed(() => {
  const quarters = asset.value?.rotation ?? 0;
  const sideways = quarters % 2 === 1;
  const { width, height } = stageSize.value;
  return {
    transform: quarters ? `rotate(${quarters * 90}deg)` : undefined,
    maxWidth: sideways && height ? `${height}px` : "100%",
    maxHeight: sideways && width ? `${width}px` : "100%",
  };
});

function goBack() {
  router.replace(browseReturnPath.value || "/library");
}

function goTo(id: number | null) {
  if (id !== null) router.replace({ name: "detail", params: { id } });
}

/** After the asset leaves the current view, show its neighbor or go back. */
function leaveCurrent() {
  const target = neighbors.value.next ?? neighbors.value.previous;
  if (target === null) goBack();
  else goTo(target);
}

async function removeCurrent(action: (ids: number[]) => Promise<void>) {
  if (!asset.value) return;
  const id = asset.value.id;
  leaveCurrent();
  await action([id]);
}

const isDeleted = computed(() => Boolean(asset.value?.deleted_at));

function onKeydown(event: KeyboardEvent) {
  const target = event.target as HTMLElement | null;
  if (target && ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName)) return;
  const modifier = event.metaKey || event.ctrlKey;
  if (event.key === "Escape") {
    goBack();
  } else if (event.key === "ArrowRight" || event.key === "ArrowDown") {
    event.preventDefault();
    goTo(neighbors.value.next);
  } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
    event.preventDefault();
    goTo(neighbors.value.previous);
  } else if (event.key === "." && asset.value && !isDeleted.value) {
    toggleFavorite([asset.value.id]);
  } else if ((event.key === "Delete" || event.key === "Backspace") && !isDeleted.value) {
    event.preventDefault();
    removeCurrent(deleteAssets);
  } else if (modifier && event.key.toLowerCase() === "i") {
    event.preventDefault();
    showInfo.value = !showInfo.value;
  }
}

function toggleFullscreen() {
  const target = stage.value;
  if (!target) return;
  if (document.fullscreenElement) document.exitFullscreen?.();
  else target.requestFullscreen?.();
}

watch([assetId, libraryPath, libraryVersion], load);

onMounted(() => {
  window.addEventListener("keydown", onKeydown);
  resizeObserver = new ResizeObserver(([entry]) => {
    stageSize.value = { width: entry.contentRect.width, height: entry.contentRect.height };
  });
  if (stage.value) resizeObserver.observe(stage.value);
  load();
});

onBeforeUnmount(() => {
  window.removeEventListener("keydown", onKeydown);
  resizeObserver?.disconnect();
  setSelection([]);
});
</script>

<template>
  <div class="detail-view grid-view">
    <header class="topbar">
      <div class="topbar-left">
        <button class="ghost" @click="goBack">{{ $t("common.back") }}</button>
      </div>
      <div class="topbar-center detail-heading">
        <strong>{{ heading }}</strong>
        <span v-if="position">{{ position }}</span>
      </div>
      <div class="topbar-right">
        <button class="ghost icon" :disabled="neighbors.previous === null" :title="$t('common.previous')" @click="goTo(neighbors.previous)">‹</button>
        <button class="ghost icon" :disabled="neighbors.next === null" :title="$t('common.next')" @click="goTo(neighbors.next)">›</button>
        <template v-if="asset && !isDeleted">
          <button
            class="ghost icon"
            :class="{ favorite: asset.favorite }"
            :title="asset.favorite ? $t('detail.unfavorite') : $t('photos.favoriteShortcut')"
            @click="toggleFavorite([asset.id])"
          >
            ♥
          </button>
          <button class="ghost icon" :title="$t('photos.rotateLeft')" @click="rotate([asset.id], -1)">⟲</button>
          <button class="ghost icon" :title="$t('photos.rotateRight')" @click="rotate([asset.id], 1)">⟳</button>
          <button class="ghost" @click="openExport([asset.id])">{{ $t("common.export") }}</button>
          <button v-if="asset.hidden" class="ghost" @click="removeCurrent((ids) => setHidden(ids, false))">
            {{ $t("common.unhide") }}
          </button>
          <button class="ghost" @click="removeCurrent(deleteAssets)">{{ $t("common.delete") }}</button>
        </template>
        <button v-else-if="asset" class="primary" @click="removeCurrent(restoreAssets)">{{ $t("common.restore") }}</button>
        <button class="ghost" :class="{ active: showInfo }" :title="$t('common.infoShortcut')" @click="showInfo = !showInfo">
          {{ $t("common.info") }}
        </button>
      </div>
    </header>

    <div class="detail-layout" :class="{ 'with-info': showInfo && asset }">
      <div ref="stage" class="detail-stage" @dblclick="toggleFullscreen">
        <template v-if="asset">
          <div v-if="mediaError" class="detail-unsupported">{{ mediaError }}</div>
          <div v-else-if="asset.media_type === 'video' && !videoSrc" class="detail-unsupported">
            {{ $t("detail.fetching") }}
          </div>
          <video
            v-else-if="asset.media_type === 'video'"
            :key="asset.id"
            :src="videoSrc ?? undefined"
            :style="mediaStyle"
            :autoplay="settings.autoplay_videos"
            controls
            @error="previewFailed = true"
          ></video>
          <img
            v-else-if="!previewFailed"
            :key="asset.id"
            :src="imageSrc"
            :alt="asset.file_name"
            :style="mediaStyle"
            @error="previewFailed = true"
          />
          <div v-if="previewFailed" class="detail-unsupported">
            {{ $t("detail.cannotPreview") }}
          </div>
        </template>
        <div v-else-if="!isLoading" class="detail-unsupported">{{ $t("detail.notFound") }}</div>
      </div>
      <InfoPanel v-if="showInfo && asset" :asset="asset" />
    </div>
  </div>
</template>

<style scoped>
/* The viewer sits directly under the toolbar. */
.detail-view {
  gap: 0;
}

.detail-view .topbar {
  margin-bottom: 0;
}

.detail-heading {
  flex-direction: column;
  align-items: center;
  gap: 2px;
  min-width: 0;
}

.detail-heading strong {
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.detail-heading span {
  font-size: 12px;
  color: #6b7280;
}

.detail-layout {
  flex: 1;
  min-height: 0;
  display: grid;
  grid-template-columns: 1fr;
  margin: 0 -28px -24px;
  background: #0b0f19;
}

.detail-layout.with-info {
  grid-template-columns: minmax(0, 1fr) 300px;
}

.detail-stage {
  position: relative;
  display: flex;
  align-items: center;
  justify-content: center;
  overflow: hidden;
  padding: 16px;
}

.detail-stage img,
.detail-stage video {
  object-fit: contain;
  transition: transform 0.2s ease;
}

.detail-unsupported {
  color: #cbd5e1;
  font-size: 14px;
  font-weight: 600;
}

.ghost.icon {
  padding: 8px 11px;
  font-size: 15px;
  line-height: 1;
}

.ghost.favorite {
  color: #e11d48;
}

.ghost.active {
  background: #c7d2fe;
}
</style>
