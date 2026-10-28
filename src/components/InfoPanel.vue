<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { api, fileSrc, type AssetFace, type AssetSummary } from "../api";
import { nameFace, removeFace } from "../stores/people";
import { settings } from "../stores/settings";
import { openAdjustDate, setFavorite, setOffload } from "../composables/useActions";
import { targets } from "../stores/storage";
import { formatDate, formatDuration, formatFileSize } from "../format";
import { currentLocale } from "../i18n";
import { t } from "../i18n";
import { libraryPath, notifyLibraryChanged, requireLibraryPath } from "../stores/library";

const props = defineProps<{ asset: AssetSummary }>();

const title = ref("");
const caption = ref("");
const keywordInput = ref("");
const knownKeywords = ref<string[]>([]);

watch(
  () => props.asset,
  (asset) => {
    title.value = asset.title ?? "";
    caption.value = asset.caption ?? "";
  },
  { immediate: true }
);

const faces = ref<AssetFace[]>([]);

async function loadFaces() {
  faces.value = libraryPath.value && settings.value.people ? await api.listAssetFaces(libraryPath.value, props.asset.id) : [];
}
watch(() => [props.asset.id, settings.value.people], loadFaces, { immediate: true });

async function onNameFace(face: AssetFace) {
  if (await nameFace(face)) await loadFaces();
}

async function onRemoveFace(face: AssetFace) {
  await removeFace(face);
  await loadFaces();
}

async function loadKnownKeywords() {
  if (libraryPath.value) {
    knownKeywords.value = await api.listKeywords(libraryPath.value);
  }
}
loadKnownKeywords();

async function saveInfo() {
  const nextTitle = title.value.trim() || null;
  const nextCaption = caption.value.trim() || null;
  if (nextTitle === props.asset.title && nextCaption === props.asset.caption) return;
  await api.updateAssetInfo(requireLibraryPath(), props.asset.id, nextTitle, nextCaption);
  await notifyLibraryChanged();
}

async function saveKeywords(keywords: string[]) {
  await api.setAssetKeywords(requireLibraryPath(), props.asset.id, keywords);
  await notifyLibraryChanged();
  await loadKnownKeywords();
}

function addKeyword() {
  const names = keywordInput.value
    .split(",")
    .map((name) => name.trim())
    .filter(Boolean);
  keywordInput.value = "";
  const existing = props.asset.keywords.map((k) => k.toLowerCase());
  const added = names.filter((name) => !existing.includes(name.toLowerCase()));
  if (added.length > 0) {
    saveKeywords([...props.asset.keywords, ...added]);
  }
}

function onKeywordKey(event: KeyboardEvent) {
  if (event.key === "Enter" || event.key === ",") {
    event.preventDefault();
    addKeyword();
  }
}

function removeKeyword(name: string) {
  saveKeywords(props.asset.keywords.filter((keyword) => keyword !== name));
}

const storageState = computed(() => {
  const asset = props.asset;
  if (asset.is_referenced) return t("info.states.referenced");
  if (asset.offloaded && !asset.offload_requested) return t("info.states.recalling");
  if (asset.offloaded) return t("info.states.offloaded");
  if (asset.offload_requested) return t("info.states.pending");
  return t("info.states.local");
});

/** "Brussels, Belgium", with the country name in the app language. */
const place = computed(() => {
  const { place_name: name, country_code: code } = props.asset;
  let country = "";
  if (code) {
    try {
      country = new Intl.DisplayNames([currentLocale()], { type: "region" }).of(code) ?? code;
    } catch {
      country = code;
    }
  }
  return [name, country].filter(Boolean).join(", ");
});
const coordinates = computed(() => {
  const { latitude, longitude } = props.asset;
  if (latitude === null || longitude === null) return "";
  const format = (value: number, positive: string, negative: string) =>
    `${Math.abs(value).toFixed(4)}° ${value >= 0 ? positive : negative}`;
  return `${format(latitude, "N", "S")}, ${format(longitude, "E", "W")}`;
});

const isRotatedSideways = computed(() => props.asset.rotation % 2 === 1);
const dimensions = computed(() => {
  const { width, height } = props.asset;
  if (!width || !height) return t("common.unknown");
  return isRotatedSideways.value ? `${height} × ${width}` : `${width} × ${height}`;
});
const exposure = computed(() => {
  const value = props.asset.exposure_time;
  if (!value) return null;
  return value >= 1 ? `${value.toFixed(1)} s` : `1/${Math.round(1 / value)} s`;
});
/** "Canon" + "Canon EOS 70D" shows once: many makers repeat the make in the model. */
const camera = computed(() => {
  const { camera_make: make, camera_model: model } = props.asset;
  if (make && model?.toLowerCase().startsWith(make.toLowerCase())) return model;
  return [make, model].filter(Boolean).join(" ") || null;
});
const exposureLine = computed(() =>
  [
    props.asset.f_number ? `f/${props.asset.f_number.toFixed(1)}` : null,
    exposure.value,
    props.asset.iso ? `ISO ${props.asset.iso}` : null,
    props.asset.focal_length ? `${props.asset.focal_length.toFixed(0)} mm` : null,
  ]
    .filter(Boolean)
    .join(" · ")
);
</script>

<template>
  <aside class="info-panel">
    <div class="info-header">
      <h3>{{ $t("info.title") }}</h3>
      <button
        class="favorite-toggle"
        :class="{ active: asset.favorite }"
        :title="asset.favorite ? $t('info.removeFavorite') : $t('info.addFavorite')"
        @click="setFavorite([asset.id], !asset.favorite)"
      >
        ♥
      </button>
    </div>

    <input
      v-model="title"
      class="info-input info-title"
      :placeholder="$t('info.addTitle')"
      @blur="saveInfo"
      @keydown.enter="($event.target as HTMLInputElement).blur()"
    />
    <textarea v-model="caption" class="info-input" rows="2" :placeholder="$t('info.addCaption')" @blur="saveInfo"></textarea>

    <div class="info-group">
      <div class="info-label">{{ $t("info.date") }}</div>
      <div class="info-row">
        <span>{{ asset.captured_at ? formatDate(asset.captured_at) : $t("common.unknown") }}</span>
        <button class="link" @click="openAdjustDate([asset.id])">{{ $t("info.adjust") }}</button>
      </div>
    </div>

    <div v-if="place || coordinates" class="info-group">
      <div class="info-label">{{ $t("info.location") }}</div>
      <div v-if="place" class="info-strong">{{ place }}</div>
      <div v-if="coordinates" class="info-muted">{{ coordinates }}</div>
      <router-link
        v-if="asset.latitude !== null && asset.longitude !== null"
        class="info-map-link"
        :to="{ path: '/map', query: { lat: asset.latitude, lon: asset.longitude } }"
      >
        {{ $t("info.showOnMap") }}
      </router-link>
    </div>

    <div v-if="faces.length > 0" class="info-group">
      <div class="info-label">{{ $t("info.people") }}</div>
      <div v-for="face in faces" :key="face.id" class="info-face">
        <img v-if="face.crop_path" :src="fileSrc(face.crop_path)" alt="" />
        <router-link v-if="face.person_id && face.name" :to="`/people/${face.person_id}`" class="info-face-name">
          {{ face.name }}
        </router-link>
        <button v-else class="link-button" @click="onNameFace(face)">{{ $t("people.addName") }}</button>
        <button
          v-if="face.person_id"
          class="link-button muted"
          :title="$t('people.notThisPerson')"
          @click="onRemoveFace(face)"
        >
          {{ face.name ? $t("people.notName", { name: face.name }) : $t("people.notThisPerson") }}
        </button>
      </div>
    </div>

    <div class="info-group">
      <div class="info-label">{{ $t("info.keywords") }}</div>
      <div class="keywords">
        <span v-for="keyword in asset.keywords" :key="keyword" class="keyword">
          {{ keyword }}
          <button :title="$t('info.removeKeyword', { keyword })" @click="removeKeyword(keyword)">×</button>
        </span>
        <input
          v-model="keywordInput"
          class="keyword-input"
          list="known-keywords"
          :placeholder="$t('info.addKeyword')"
          @keydown="onKeywordKey"
          @blur="keywordInput && addKeyword()"
        />
        <datalist id="known-keywords">
          <option v-for="keyword in knownKeywords" :key="keyword" :value="keyword" />
        </datalist>
      </div>
    </div>

    <div v-if="camera || exposureLine" class="info-group">
      <div class="info-label">{{ $t("info.camera") }}</div>
      <div v-if="camera" class="info-strong">{{ camera }}</div>
      <div v-if="asset.lens_model" class="info-muted">{{ asset.lens_model }}</div>
      <div v-if="exposureLine" class="info-muted">{{ exposureLine }}</div>
    </div>

    <div v-if="asset.added_by" class="info-group">
      <div class="info-muted">{{ $t("info.addedBy", { name: asset.added_by }) }}</div>
    </div>

    <div v-if="targets.length > 0 || asset.offloaded" class="info-group">
      <div class="info-label">{{ $t("info.storage") }}</div>
      <div class="info-muted">{{ storageState }}</div>
      <div v-for="copy in asset.copies" :key="copy.target_name" class="info-muted">
        {{ copy.verified_at ? "✓" : "…" }} {{ copy.target_name }}
        {{ copy.verified_at ? $t("info.verified", { date: formatDate(copy.verified_at) }) : $t("info.verifying") }}
      </div>
      <div v-if="asset.copies.length === 0 && !asset.is_referenced" class="info-muted">{{ $t("info.notBackedUp") }}</div>
      <div v-if="!asset.is_referenced" class="info-actions">
        <button v-if="asset.offload_requested" class="link" @click="setOffload([asset.id], false)">
          {{ $t("photos.keepLocal") }}
        </button>
        <button v-else class="link" @click="setOffload([asset.id], true)">{{ $t("photos.offload") }}</button>
      </div>
    </div>

    <div class="info-group">
      <div class="info-label">{{ $t("info.file") }}</div>
      <div class="info-strong info-break">{{ asset.file_name }}</div>
      <div class="info-muted">
        {{ (asset.format ?? "").toUpperCase() }} · {{ dimensions }} · {{ formatFileSize(asset.file_size) }}
        <template v-if="asset.duration"> · {{ formatDuration(asset.duration) }}</template>
      </div>
      <div class="info-muted">{{ $t("info.imported", { date: formatDate(asset.imported_at) }) }}</div>
      <div v-if="asset.is_referenced" class="info-muted">{{ $t("info.referencedFile") }}</div>
      <div class="info-muted info-break">{{ asset.original_path }}</div>
    </div>
  </aside>
</template>

<style scoped>
.info-panel {
  display: flex;
  flex-direction: column;
  gap: 14px;
  padding: 16px;
  overflow-y: auto;
  border-left: 1px solid #e5e7eb;
  background: #ffffff;
}

.info-header {
  display: flex;
  justify-content: space-between;
  align-items: center;
}

.info-header h3 {
  margin: 0;
  font-size: 16px;
}

.favorite-toggle {
  font-size: 20px;
  color: #cbd5e1;
}

.favorite-toggle.active {
  color: #e11d48;
}

.info-input {
  width: 100%;
  border: 1px solid transparent;
  border-radius: 8px;
  padding: 6px 8px;
  font: inherit;
  font-size: 13px;
  background: #f8fafc;
  resize: vertical;
}

.info-input:hover,
.info-input:focus {
  border-color: #c7d2fe;
  background: #ffffff;
}

.info-title {
  font-weight: 600;
  font-size: 15px;
}

.info-face {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 13px;
}

.info-face img {
  width: 36px;
  height: 36px;
  border-radius: 50%;
  object-fit: cover;
}

.info-face-name {
  font-weight: 600;
  color: #111827;
}

.link-button {
  border: none;
  background: none;
  padding: 0;
  font-size: 12px;
  color: #4338ca;
  cursor: pointer;
}

.link-button.muted {
  margin-left: auto;
  color: #9ca3af;
}

.info-map-link {
  font-size: 12px;
  color: #4338ca;
}

.info-group {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.info-label {
  font-size: 11px;
  text-transform: uppercase;
  letter-spacing: 0.08em;
  font-weight: 700;
  color: #6b7280;
}

.info-row {
  display: flex;
  justify-content: space-between;
  align-items: center;
  font-size: 13px;
}

.info-strong {
  font-size: 13px;
  font-weight: 600;
}

.info-muted {
  font-size: 12px;
  color: #6b7280;
}

.info-break {
  overflow-wrap: anywhere;
}

.info-actions {
  display: flex;
  gap: 10px;
}

.link {
  color: #4338ca;
  font-size: 12px;
  font-weight: 600;
}

.keywords {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}

.keyword {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 3px 4px 3px 9px;
  border-radius: 999px;
  background: #eef2ff;
  color: #3730a3;
  font-size: 12px;
  font-weight: 600;
}

.keyword button {
  color: #6366f1;
  font-size: 13px;
  line-height: 1;
  padding: 0 3px;
}

.keyword-input {
  flex: 1;
  min-width: 100px;
  border: 1px dashed #c7d2fe;
  border-radius: 999px;
  padding: 3px 10px;
  font: inherit;
  font-size: 12px;
}
</style>
