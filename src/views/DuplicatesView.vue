<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from "vue";
import { useRouter } from "vue-router";
import { ask } from "@tauri-apps/plugin-dialog";
import { useI18n } from "vue-i18n";
import { api, fileSrc, type DuplicateItem, type DuplicateSet } from "../api";
import { formatDate, formatFileSize } from "../format";
import { analysisStatus, finishedAnalysis } from "../stores/analysis";
import { libraryPath, libraryVersion, notifyLibraryChanged, requireLibraryPath } from "../stores/library";
import { browseQuery, browseReturnPath } from "../stores/selection";

const PAGE = 40;

const { t } = useI18n();
const router = useRouter();
const sets = ref<DuplicateSet[]>([]);
const loaded = ref(false);
const busy = ref(false);
/** The item to keep, by set (first item id); the suggested one by default. */
const keep = reactive(new Map<number, number>());
const shown = reactive({ copies: PAGE, shots: PAGE });

const setKey = (set: DuplicateSet) => set.items[0].id;
const keptId = (set: DuplicateSet) => keep.get(setKey(set)) ?? set.items[0].id;
const others = (set: DuplicateSet) => set.items.filter((item) => item.id !== keptId(set)).map((item) => item.id);

const sections = computed(() =>
  (["copies", "shots"] as const)
    .map((kind) => {
      const all = sets.value.filter((set) => set.kind === kind);
      return { kind, all, visible: all.slice(0, shown[kind]) };
    })
    .filter((section) => section.all.length > 0)
);

const copies = computed(() => sets.value.filter((set) => set.kind === "copies"));

const summary = computed(() => {
  const extra = sets.value.reduce((sum, set) => sum + set.items.length - 1, 0);
  const bytes = sets.value.reduce(
    (sum, set) => sum + set.items.filter((item) => item.id !== keptId(set)).reduce((s, item) => s + (item.file_size ?? 0), 0),
    0
  );
  return [t("duplicates.sets", sets.value.length), t("duplicates.items", extra), t("duplicates.freed", { size: formatFileSize(bytes) })].join(" · ");
});

const scanning = computed(() => {
  const status = analysisStatus.value;
  return status?.state === "running" && status.task === "duplicates" ? status : null;
});

function describe(item: DuplicateItem) {
  const parts = [];
  if (item.width && item.height) parts.push(`${item.width}×${item.height}`);
  if (item.file_size) parts.push(formatFileSize(item.file_size));
  if (item.format) parts.push(item.format.toUpperCase());
  return parts.join(" · ");
}

async function refresh() {
  // At startup this view can open before the library.
  if (!libraryPath.value) return;
  sets.value = await api.listDuplicates(requireLibraryPath());
  loaded.value = true;
}

function openItem(set: DuplicateSet, item: DuplicateItem) {
  // Browse the set in the viewer, to compare its items.
  browseQuery.value = { scope: { kind: "library" }, only_ids: set.items.map((i) => i.id) };
  browseReturnPath.value = "/duplicates";
  void router.push({ name: "detail", params: { id: item.id } });
}

async function apply(task: () => Promise<void>, done: DuplicateSet[]) {
  busy.value = true;
  try {
    await task();
    const removed = new Set(done);
    sets.value = sets.value.filter((set) => !removed.has(set));
    await notifyLibraryChanged();
  } finally {
    busy.value = false;
  }
}

function merge(set: DuplicateSet) {
  return apply(() => api.mergeDuplicates(requireLibraryPath(), [{ keep: keptId(set), others: others(set) }]), [set]);
}

function dismiss(set: DuplicateSet) {
  return apply(() => api.dismissDuplicates(requireLibraryPath(), set.items.map((item) => item.id)), [set]);
}

async function mergeAllCopies() {
  const list = copies.value;
  const items = list.reduce((sum, set) => sum + set.items.length - 1, 0);
  const confirmed = await ask(t("duplicates.mergeAllConfirm", { sets: list.length, items }), {
    title: t("duplicates.mergeAllTitle"),
    kind: "warning",
    okLabel: t("duplicates.mergeAll", { n: list.length }),
    cancelLabel: t("common.cancel"),
  });
  if (!confirmed) return;
  await apply(
    () => api.mergeDuplicates(requireLibraryPath(), list.map((set) => ({ keep: keptId(set), others: others(set) }))),
    list
  );
}

onMounted(refresh);
watch([libraryVersion, libraryPath], refresh);
watch(finishedAnalysis, (finished) => {
  if (finished?.kind === "duplicates") void refresh();
});
</script>

<template>
  <div class="library-view">
    <header class="topbar">
      <div class="topbar-left">
        <div class="breadcrumb">{{ $t("duplicates.title") }}</div>
      </div>
      <div class="topbar-center"></div>
      <div class="topbar-right">
        <button v-if="copies.length > 0" class="primary" :disabled="busy" @click="mergeAllCopies">
          {{ $t("duplicates.mergeAll", { n: copies.length }) }}
        </button>
      </div>
    </header>

    <div class="dupes-scroll">
      <p v-if="scanning" class="dupes-note">
        {{ $t("duplicates.scanning", { done: scanning.done, total: scanning.total }) }}
      </p>
      <div v-if="loaded && sets.length === 0" class="dupes-message">
        {{ scanning ? $t("duplicates.noneYet") : $t("duplicates.none") }}
      </div>
      <p v-else-if="sets.length > 0" class="dupes-summary">{{ summary }}</p>

      <section v-for="section in sections" :key="section.kind" class="dupes-section">
        <h3>{{ $t(`duplicates.${section.kind}`) }}</h3>
        <p class="dupes-hint">{{ $t(`duplicates.${section.kind}Hint`) }}</p>
        <article v-for="set in section.visible" :key="setKey(set)" class="dupe-set">
          <div class="dupe-items">
            <button
              v-for="item in set.items"
              :key="item.id"
              class="dupe-item"
              :class="{ keep: item.id === keptId(set) }"
              :title="item.file_name"
              @click="keep.set(setKey(set), item.id)"
              @dblclick="openItem(set, item)"
            >
              <div class="dupe-thumb">
                <img v-if="item.thumb_path" :src="fileSrc(item.thumb_path, item.thumb_version)" alt="" loading="lazy" decoding="async" />
                <span v-if="item.id === keptId(set)" class="dupe-badge">{{ $t("duplicates.keep") }}</span>
                <span v-if="item.favorite" class="dupe-favorite">♥</span>
              </div>
              <div class="dupe-info">
                <strong>{{ describe(item) }}</strong>
                <span>{{ formatDate(item.captured_at) }}</span>
                <span class="dupe-name">{{ item.file_name }}</span>
              </div>
            </button>
          </div>
          <div class="dupe-actions">
            <button class="primary" :disabled="busy" @click="merge(set)">
              {{ $t("duplicates.merge", { n: set.items.length - 1 }) }}
            </button>
            <button class="ghost" :disabled="busy" @click="dismiss(set)">{{ $t("duplicates.notDuplicates") }}</button>
          </div>
        </article>
        <button
          v-if="section.all.length > section.visible.length"
          class="ghost dupes-more"
          @click="shown[section.kind] += PAGE"
        >
          {{ $t("duplicates.showMore", { n: section.all.length - section.visible.length }) }}
        </button>
      </section>
    </div>
  </div>
</template>

<style scoped>
.dupes-scroll {
  flex: 1;
  overflow-y: auto;
  padding: 24px;
}

.dupes-message {
  max-width: 480px;
  margin: 80px auto;
  text-align: center;
  color: #4b5563;
}

.dupes-summary,
.dupes-note {
  margin: 0 0 20px;
  color: #374151;
}

.dupes-note {
  color: #6b7280;
}

.dupes-section {
  margin-bottom: 32px;
}

.dupes-section h3 {
  font-size: 22px;
  margin: 0 0 4px;
}

.dupes-hint {
  margin: 0 0 14px;
  font-size: 13px;
  color: #6b7280;
}

.dupe-set {
  display: flex;
  align-items: center;
  gap: 16px;
  padding: 12px;
  margin-bottom: 10px;
  border-radius: 14px;
  background: #f3f4f6;
  /* Long lists: off-screen sets are not laid out. */
  content-visibility: auto;
  contain-intrinsic-size: auto 210px;
}

.dupe-items {
  flex: 1;
  display: flex;
  gap: 12px;
  overflow-x: auto;
}

.dupe-item {
  flex: 0 0 170px;
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 6px;
  border: 2px solid transparent;
  border-radius: 12px;
  background: transparent;
  text-align: left;
}

.dupe-item.keep {
  border-color: #2563eb;
  background: #ffffff;
}

.dupe-thumb {
  position: relative;
  height: 120px;
  border-radius: 8px;
  overflow: hidden;
  background: #e5e7eb;
}

.dupe-thumb img {
  width: 100%;
  height: 100%;
  object-fit: cover;
  display: block;
}

.dupe-badge {
  position: absolute;
  left: 6px;
  top: 6px;
  padding: 2px 8px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  color: #ffffff;
  background: #2563eb;
}

.dupe-favorite {
  position: absolute;
  right: 6px;
  bottom: 4px;
  color: #ffffff;
  text-shadow: 0 0 3px rgba(0, 0, 0, 0.6);
}

.dupe-info {
  display: flex;
  flex-direction: column;
  font-size: 12px;
  color: #4b5563;
}

.dupe-info strong {
  color: #111827;
  font-weight: 600;
}

.dupe-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: #9ca3af;
}

.dupe-actions {
  display: flex;
  flex-direction: column;
  gap: 8px;
  flex: 0 0 auto;
}

.dupes-more {
  margin-top: 4px;
}
</style>
