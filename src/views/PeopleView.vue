<script setup lang="ts">
import { computed, onMounted, watch } from "vue";
import { fileSrc, type PersonSummary } from "../api";
import { analysisStatus } from "../stores/analysis";
import { libraryVersion } from "../stores/library";
import { namePerson, people, refreshPeople, setPersonHidden } from "../stores/people";
import { settings } from "../stores/settings";

const named = computed(() => people.value.filter((person) => person.name && !person.hidden));
const unnamed = computed(() => people.value.filter((person) => !person.name && !person.hidden));
const hiddenPeople = computed(() => people.value.filter((person) => person.hidden));
const analyzing = computed(() => analysisStatus.value?.state === "running" && analysisStatus.value.task === "faces");

const sections = computed(() =>
  [
    { key: "named", title: "", people: named.value },
    { key: "unnamed", title: "people.unnamed", people: unnamed.value },
  ].filter((section) => section.people.length > 0)
);

function cropUrl(person: PersonSummary) {
  return person.crop_path ? fileSrc(person.crop_path) : "";
}

onMounted(refreshPeople);
watch(libraryVersion, refreshPeople);
</script>

<template>
  <div class="library-view">
    <header class="topbar">
      <div class="topbar-left">
        <div class="breadcrumb">{{ $t("people.title") }}</div>
      </div>
      <div class="topbar-center"></div>
      <div class="topbar-right"></div>
    </header>

    <div class="people-scroll">
      <div v-if="!settings.people" class="people-message">
        <p>{{ $t("people.off") }}</p>
        <router-link to="/settings?tab=analysis" class="ghost-link">{{ $t("people.openSettings") }}</router-link>
      </div>
      <div v-else-if="people.length === 0" class="people-message">
        <p>{{ analyzing ? $t("people.analyzing") : $t("people.none") }}</p>
      </div>
      <template v-else>
        <section v-for="section in sections" :key="section.key" class="people-section">
          <h3 v-if="section.title">{{ $t(section.title) }}</h3>
          <div class="people-grid">
            <div v-for="person in section.people" :key="person.id" class="person-card">
              <router-link :to="`/people/${person.id}`" class="person-link">
                <img v-if="person.crop_path" class="person-face" :src="cropUrl(person)" alt="" />
                <div v-else class="person-face"></div>
              </router-link>
              <button v-if="person.name" class="person-name" :title="$t('people.renameTitle')" @click="namePerson(person)">
                {{ person.name }}
              </button>
              <button v-else class="person-name add" @click="namePerson(person)">{{ $t("people.addName") }}</button>
              <div class="person-count">{{ $t("common.items", person.asset_count) }}</div>
              <button class="person-hide" @click="setPersonHidden(person, true)">{{ $t("common.hide") }}</button>
            </div>
          </div>
        </section>
        <details v-if="hiddenPeople.length > 0" class="people-section">
          <summary>{{ $t("people.hidden", { n: hiddenPeople.length }) }}</summary>
          <div class="people-grid">
            <div v-for="person in hiddenPeople" :key="person.id" class="person-card muted">
              <img v-if="person.crop_path" class="person-face" :src="cropUrl(person)" alt="" />
              <div class="person-name">{{ person.name ?? $t("people.unnamedPerson") }}</div>
              <button class="person-hide" @click="setPersonHidden(person, false)">{{ $t("common.unhide") }}</button>
            </div>
          </div>
        </details>
      </template>
    </div>
  </div>
</template>

<style scoped>
.people-scroll {
  flex: 1;
  overflow-y: auto;
  padding: 24px;
}

.people-message {
  max-width: 480px;
  margin: 80px auto;
  text-align: center;
  color: #4b5563;
}

.ghost-link {
  color: #4338ca;
  font-weight: 600;
}

.people-section {
  margin-bottom: 28px;
}

.people-section h3,
.people-section summary {
  font-size: 13px;
  font-weight: 700;
  color: #6b7280;
  text-transform: uppercase;
  letter-spacing: 0.04em;
  margin: 0 0 14px;
  cursor: default;
}

.people-section summary {
  cursor: pointer;
}

.people-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(132px, 1fr));
  gap: 20px 16px;
}

.person-card {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 4px;
  position: relative;
}

.person-card.muted {
  opacity: 0.7;
}

.person-face {
  width: 112px;
  height: 112px;
  border-radius: 50%;
  object-fit: cover;
  background: #e5e7eb;
  display: block;
}

.person-link:hover .person-face {
  box-shadow: 0 0 0 3px #6366f1;
}

.person-name {
  border: none;
  background: none;
  font-size: 14px;
  font-weight: 600;
  color: #111827;
  cursor: pointer;
  padding: 2px 6px;
}

.person-name.add {
  color: #4338ca;
}

.person-count {
  font-size: 12px;
  color: #6b7280;
}

.person-hide {
  border: none;
  background: none;
  font-size: 11px;
  color: #9ca3af;
  cursor: pointer;
  visibility: hidden;
}

.person-card:hover .person-hide {
  visibility: visible;
}
</style>
