<script setup lang="ts">
import { computed, onMounted, watch } from "vue";
import { fileSrc, type EventSummary } from "../api";
import { eventDates, eventPeople, eventTitle, events, refreshEvents, trips, tripTitle } from "../stores/events";
import { api } from "../api";
import { libraryPath, libraryVersion, requireLibraryPath } from "../stores/library";
import { dismissSuggestion, openShare, refreshSharing, suggestions } from "../stores/sharing";
import type { ShareSuggestion } from "../api";

/** Events grouped by year, newest first. */
const years = computed(() => {
  const groups = new Map<string, EventSummary[]>();
  for (const event of events.value) {
    const year = event.start_at.slice(0, 4);
    groups.set(year, [...(groups.get(year) ?? []), event]);
  }
  return [...groups.entries()].map(([year, items]) => ({ year, items }));
});

const suggestionCards = computed(() =>
  suggestions.value
    .map((suggestion) => ({ suggestion, event: events.value.find((event) => event.id === suggestion.event_id) }))
    .filter((card) => card.event)
);

async function shareSuggestion(suggestion: ShareSuggestion, event: EventSummary) {
  const ids = await api.suggestionAssets(requireLibraryPath(), suggestion.event_id, suggestion.group_id);
  // The dialog can widen to the whole event: pass every photo, filtered there.
  const all = await api.listAssetIds(requireLibraryPath(), { scope: { kind: "event", event_id: event.id } }, 0, 100_000);
  openShare(all.length ? all : ids, eventTitle(event), eventDates(event), suggestion);
}

async function refresh() {
  await Promise.all([refreshEvents(), refreshSharing()]);
}

onMounted(refresh);
watch([libraryVersion, libraryPath], refresh);
</script>

<template>
  <div class="library-view">
    <header class="topbar">
      <div class="topbar-left">
        <div class="breadcrumb">{{ $t("events.title") }}</div>
      </div>
      <div class="topbar-center"></div>
      <div class="topbar-right"></div>
    </header>

    <div class="events-scroll">
      <div v-if="events.length === 0" class="events-message">{{ $t("events.none") }}</div>
      <section v-if="suggestionCards.length > 0" class="suggestions">
        <div v-for="{ suggestion, event } in suggestionCards" :key="`${suggestion.event_id}-${suggestion.group_id}`" class="suggestion">
          <img v-if="event!.cover_path" :src="fileSrc(event!.cover_path, event!.cover_version)" alt="" />
          <div class="suggestion-text">
            <strong>{{ $t("share.suggestion", { event: eventTitle(event!), group: suggestion.group_name }) }}</strong>
            <span>
              {{ $t("share.suggestionCount", suggestion.asset_count) }}
              <template v-if="suggestion.status === 'prepared'"> · {{ $t("share.ready") }}</template>
            </span>
          </div>
          <button class="primary" @click="shareSuggestion(suggestion, event!)">{{ $t("share.button") }}</button>
          <button class="ghost" @click="dismissSuggestion(suggestion)">{{ $t("share.dismiss") }}</button>
        </div>
      </section>
      <section v-if="trips.length > 0" class="events-year">
        <h3>{{ $t("events.trips") }}</h3>
        <div class="events-grid">
          <router-link v-for="trip in trips" :key="trip.id" :to="`/trips/${trip.id}`" class="event-card trip">
            <img v-if="trip.cover_path" :src="fileSrc(trip.cover_path, trip.cover_version)" alt="" />
            <div v-else class="event-cover-empty"></div>
            <div class="event-text">
              <div class="event-title">{{ tripTitle(trip) }}</div>
              <div class="event-meta">
                {{ eventDates(trip) }} · {{ $t("common.items", trip.asset_count) }}
              </div>
            </div>
          </router-link>
        </div>
      </section>
      <section v-for="group in years" :key="group.year" class="events-year">
        <h3>{{ group.year }}</h3>
        <div class="events-grid">
          <router-link v-for="event in group.items" :key="event.id" :to="`/events/${event.id}`" class="event-card">
            <img v-if="event.cover_path" :src="fileSrc(event.cover_path, event.cover_version)" alt="" />
            <div v-else class="event-cover-empty"></div>
            <div class="event-text">
              <div class="event-title">{{ eventTitle(event) }}</div>
              <div class="event-meta">
                {{ eventDates(event) }} · {{ $t("common.items", event.asset_count) }}
              </div>
              <div v-if="event.people.length > 0" class="event-meta">{{ eventPeople(event) }}</div>
            </div>
          </router-link>
        </div>
      </section>
    </div>
  </div>
</template>

<style scoped>
.events-scroll {
  flex: 1;
  overflow-y: auto;
  padding: 24px;
}

.events-message {
  max-width: 480px;
  margin: 80px auto;
  text-align: center;
  color: #4b5563;
}

.suggestions {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin-bottom: 28px;
}

.suggestion {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 10px 12px;
  border-radius: 12px;
  background: #eef2ff;
}

.suggestion img {
  width: 48px;
  height: 48px;
  object-fit: cover;
  border-radius: 8px;
}

.suggestion-text {
  flex: 1;
  display: flex;
  flex-direction: column;
  font-size: 13px;
  color: #374151;
}

.events-year h3 {
  font-size: 22px;
  margin: 0 0 14px;
}

.events-year {
  margin-bottom: 32px;
}

.events-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(260px, 1fr));
  gap: 18px;
}

.event-card {
  position: relative;
  display: block;
  border-radius: 14px;
  overflow: hidden;
  aspect-ratio: 4 / 3;
  background: #1f2937;
  color: white;
  text-decoration: none;
}

.event-card img,
.event-cover-empty {
  width: 100%;
  height: 100%;
  object-fit: cover;
  display: block;
}

.event-card:hover img {
  transform: scale(1.03);
}

.event-card img {
  transition: transform 0.2s ease;
}

.event-text {
  position: absolute;
  inset: auto 0 0 0;
  padding: 36px 14px 12px;
  background: linear-gradient(transparent, rgba(0, 0, 0, 0.7));
}

.event-title {
  font-size: 17px;
  font-weight: 700;
}

.event-meta {
  font-size: 12px;
  opacity: 0.9;
}
</style>
