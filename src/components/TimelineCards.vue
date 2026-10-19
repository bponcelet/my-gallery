<script setup lang="ts">
import { nextTick, ref, watch } from "vue";
import { fileSrc, type Granularity, type TimelineGroup } from "../api";
import { formatGroupLabel } from "../format";

const props = defineProps<{
  groups: TimelineGroup[];
  granularity: Granularity;
  /** Key prefix (e.g. a year) of the card to scroll into view. */
  focusKey?: string | null;
}>();

const emit = defineEmits<{ select: [group: TimelineGroup] }>();
const container = ref<HTMLElement | null>(null);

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
    >
      <img
        v-if="group.cover_path"
        :src="fileSrc(group.cover_path, group.cover_version)"
        alt=""
        loading="lazy"
        decoding="async"
      />
      <div v-else class="timeline-card-empty"></div>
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

.timeline-card-caption span {
  font-size: 12px;
  opacity: 0.85;
}
</style>
