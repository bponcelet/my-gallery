<script setup lang="ts">
import { nextTick, ref, shallowRef, watch } from "vue";
import { fileSrc, type Granularity, type TimelineGroup, type TimelineSample } from "../api";
import { formatGroupLabel } from "../format";

const props = defineProps<{
  groups: TimelineGroup[];
  granularity: Granularity;
  /** Key prefix (e.g. a year) of the card to scroll into view. */
  focusKey?: string | null;
  /** Thumbnails of a card from its first to its last item (hover preview). */
  loadSamples?: (group: TimelineGroup) => Promise<TimelineSample[]>;
}>();

const emit = defineEmits<{ select: [group: TimelineGroup] }>();
const container = ref<HTMLElement | null>(null);

// --- Hover preview: moving across a card goes from its first photo (left)
// to its last one (right), like Apple Photos.
const samples = shallowRef(new Map<string, TimelineSample[]>());
const hovered = ref<{ key: string; position: number } | null>(null);
const loading = new Set<string>();

watch(
  () => props.groups,
  () => (samples.value = new Map()),
);

async function onEnter(group: TimelineGroup, event: PointerEvent) {
  onMove(group, event);
  if (!props.loadSamples || samples.value.has(group.key) || loading.has(group.key)) return;
  loading.add(group.key);
  try {
    const list = await props.loadSamples(group);
    // Decode them ahead so moving across the card is instant.
    for (const sample of list) new Image().src = fileSrc(sample.thumb_path, sample.thumb_version);
    samples.value = new Map(samples.value).set(group.key, list);
  } catch (error) {
    console.warn("[timeline] preview", error);
  } finally {
    loading.delete(group.key);
  }
}

function onMove(group: TimelineGroup, event: PointerEvent) {
  const card = event.currentTarget as HTMLElement;
  const rect = card.getBoundingClientRect();
  const position = Math.min(0.9999, Math.max(0, (event.clientX - rect.left) / rect.width));
  hovered.value = { key: group.key, position };
}

/** The sample under the pointer, if this card is hovered and has samples. */
function preview(group: TimelineGroup): TimelineSample | null {
  if (hovered.value?.key !== group.key) return null;
  const list = samples.value.get(group.key);
  if (!list || list.length === 0) return null;
  return list[Math.floor(hovered.value.position * list.length)];
}

function imageSrc(group: TimelineGroup) {
  const sample = preview(group);
  if (sample) return fileSrc(sample.thumb_path, sample.thumb_version);
  return group.cover_path ? fileSrc(group.cover_path, group.cover_version) : "";
}

watch(
  () => [props.focusKey, props.groups.length] as const,
  async ([key]) => {
    if (!key) return;
    await nextTick();
    const card = container.value?.querySelector<HTMLElement>(`[data-key^="${key}"]`);
    card?.scrollIntoView({ block: "start" });
  },
  { immediate: true }
);
</script>

<template>
  <div ref="container" class="timeline-cards" :class="granularity">
    <button
      v-for="group in groups"
      :key="group.key"
      class="timeline-card"
      :data-key="group.key"
      @click="emit('select', group)"
      @pointerenter="onEnter(group, $event)"
      @pointermove="onMove(group, $event)"
      @pointerleave="hovered = null"
    >
      <img v-if="imageSrc(group)" :src="imageSrc(group)" alt="" loading="lazy" decoding="async" />
      <div v-else class="timeline-card-empty"></div>
      <div v-if="preview(group)" class="timeline-card-scrub">
        <span :style="{ left: `${(hovered?.position ?? 0) * 100}%` }"></span>
      </div>
      <div class="timeline-card-caption">
        <strong>{{ formatGroupLabel(group.key, granularity) }}</strong>
        <span>{{ $t("timeline.items", group.count) }}</span>
      </div>
    </button>
  </div>
</template>

<style scoped>
.timeline-cards {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  display: grid;
  gap: 16px;
  align-content: start;
  /* Rows as tall as their cards: the cards clip their content, so without
     this the rows of a long timeline are squeezed into the visible height
     and the cards overlap. */
  grid-auto-rows: max-content;
  margin: 0 -28px -24px;
  padding: 0 28px 24px;
}

.timeline-cards.year {
  grid-template-columns: repeat(auto-fill, minmax(320px, 1fr));
}

.timeline-cards.month {
  grid-template-columns: repeat(auto-fill, minmax(240px, 1fr));
}

.timeline-card {
  position: relative;
  aspect-ratio: 4 / 3;
  border-radius: 14px;
  overflow: hidden;
  padding: 0;
  background: #e2e8f0;
  box-shadow: 0 10px 24px rgba(15, 23, 42, 0.12);
  transition: transform 0.15s ease;
}

.timeline-card:hover {
  transform: translateY(-2px);
}

.timeline-card img,
.timeline-card-empty {
  width: 100%;
  height: 100%;
  object-fit: cover;
  display: block;
}

.timeline-card-caption {
  position: absolute;
  inset: auto 0 0 0;
  display: flex;
  justify-content: space-between;
  align-items: flex-end;
  padding: 28px 14px 12px;
  color: #ffffff;
  background: linear-gradient(transparent, rgba(0, 0, 0, 0.6));
  text-align: left;
}

.timeline-card-caption strong {
  font-size: 18px;
}

.timeline-card.year .timeline-card-caption strong,
.year .timeline-card-caption strong {
  font-size: 26px;
}

.timeline-card-scrub {
  position: absolute;
  left: 10px;
  right: 10px;
  top: 10px;
  height: 3px;
  border-radius: 2px;
  background: rgba(255, 255, 255, 0.35);
  pointer-events: none;
}

.timeline-card-scrub span {
  position: absolute;
  top: -2px;
  width: 7px;
  height: 7px;
  margin-left: -3px;
  border-radius: 50%;
  background: #ffffff;
  box-shadow: 0 0 3px rgba(0, 0, 0, 0.5);
}

.timeline-card-caption span {
  font-size: 12px;
  opacity: 0.85;
}
</style>
