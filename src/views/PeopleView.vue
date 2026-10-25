<script lang="ts">
/** Scroll position of the list, restored when coming back from a person. */
let savedScroll = 0;
</script>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useRouter } from "vue-router";
import { fileSrc, type PersonSummary } from "../api";
import { analysisStatus } from "../stores/analysis";
import { libraryPath, libraryVersion } from "../stores/library";
import { mergeIntoOne, namePerson, people, refreshPeople, setPersonHidden } from "../stores/people";
import type { Automation, PersonGroup } from "../api";
import { deleteGroup, groups, newGroup, refreshSharing, renameGroup, setGroupAutomation, setGroupMembers } from "../stores/sharing";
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

const namedPeople = computed(() => people.value.filter((person) => person.name));

function candidates(group: PersonGroup) {
  return namedPeople.value.filter((person) => !group.members.some((member) => member.person_id === person.id));
}

function addMember(group: PersonGroup, value: string) {
  const id = Number(value);
  if (id) void setGroupMembers(group, [...group.members.map((member) => member.person_id), id]);
}

function removeMember(group: PersonGroup, personId: number) {
  void setGroupMembers(group, group.members.map((member) => member.person_id).filter((id) => id !== personId));
}

const router = useRouter();
const scroller = ref<HTMLElement | null>(null);

// --- Merging: select people (Select, or Ctrl/Cmd-click), or drag a face
// onto another one.
const selecting = ref(false);
const selected = ref(new Set<number>());
const dragged = ref<number | null>(null);
const dropTarget = ref<number | null>(null);

function toggle(person: PersonSummary) {
  const next = new Set(selected.value);
  if (next.has(person.id)) next.delete(person.id);
  else next.add(person.id);
  selected.value = next;
}

function onFaceClick(event: MouseEvent, person: PersonSummary) {
  if (selecting.value || event.ctrlKey || event.metaKey || event.shiftKey) {
    selecting.value = true;
    toggle(person);
    return;
  }
  void router.push(`/people/${person.id}`);
}

function stopSelecting() {
  selecting.value = false;
  selected.value = new Set();
}

async function mergeSelected() {
  const list = people.value.filter((person) => selected.value.has(person.id));
  if (await mergeIntoOne(list)) stopSelecting();
}

function onDragStart(event: DragEvent, person: PersonSummary) {
  dragged.value = person.id;
  event.dataTransfer?.setData("text/plain", String(person.id));
  if (event.dataTransfer) event.dataTransfer.effectAllowed = "move";
}

function onDragOver(event: DragEvent, person: PersonSummary) {
  if (dragged.value === null || dragged.value === person.id) return;
  event.preventDefault();
  dropTarget.value = person.id;
}

async function onDrop(person: PersonSummary) {
  const source = people.value.find((item) => item.id === dragged.value);
  dragged.value = null;
  dropTarget.value = null;
  if (source && source.id !== person.id) await mergeIntoOne([person, source]);
}

function onDragEnd() {
  dragged.value = null;
  dropTarget.value = null;
}

async function refresh() {
  await Promise.all([refreshPeople(), refreshSharing()]);
}

onMounted(async () => {
  await refresh();
  await nextTick();
  if (scroller.value) scroller.value.scrollTop = savedScroll;
});
onBeforeUnmount(() => {
  savedScroll = scroller.value?.scrollTop ?? 0;
});
// At startup this view can open before the library.
watch([libraryVersion, libraryPath], refresh);
</script>

<template>
  <div class="library-view">
    <header class="topbar">
      <div class="topbar-left">
        <div class="breadcrumb">{{ $t("people.title") }}</div>
      </div>
      <div class="topbar-center"></div>
      <div class="topbar-right">
        <template v-if="selecting">
          <span class="people-selected">{{ $t("people.selected", selected.size) }}</span>
          <button class="primary" :disabled="selected.size < 2" @click="mergeSelected">
            {{ $t("people.mergeCount", { n: selected.size }) }}
          </button>
          <button class="ghost" @click="stopSelecting">{{ $t("common.cancel") }}</button>
        </template>
        <button v-else-if="named.length + unnamed.length > 1" class="ghost" @click="selecting = true">
          {{ $t("people.select") }}
        </button>
      </div>
    </header>

    <div ref="scroller" class="people-scroll">
      <p v-if="selecting" class="people-hint">{{ $t("people.selectHint") }}</p>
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
            <div
              v-for="person in section.people"
              :key="person.id"
              class="person-card"
              :class="{ selected: selected.has(person.id), 'drop-target': dropTarget === person.id }"
              @dragover="onDragOver($event, person)"
              @dragleave="dropTarget === person.id && (dropTarget = null)"
              @drop.prevent="onDrop(person)"
            >
              <a
                :href="`#/people/${person.id}`"
                class="person-link"
                draggable="true"
                @click.prevent="onFaceClick($event, person)"
                @dragstart="onDragStart($event, person)"
                @dragend="onDragEnd"
              >
                <img v-if="person.crop_path" class="person-face" :src="cropUrl(person)" alt="" draggable="false" />
                <div v-else class="person-face"></div>
                <span v-if="selecting" class="person-check">{{ selected.has(person.id) ? "✓" : "" }}</span>
              </a>
              <button v-if="person.name" class="person-name" :title="$t('people.renameTitle')" @click="namePerson(person)">
                {{ person.name }}
              </button>
              <button v-else class="person-name add" @click="namePerson(person)">{{ $t("people.addName") }}</button>
              <div class="person-count">{{ $t("common.items", person.asset_count) }}</div>
              <button class="person-hide" @click="setPersonHidden(person, true)">{{ $t("common.hide") }}</button>
            </div>
          </div>
        </section>
        <section v-if="namedPeople.length > 0" class="people-section">
          <h3>{{ $t("groups.title") }}</h3>
          <p class="groups-help">{{ $t("groups.help") }}</p>
          <div v-for="group in groups" :key="group.id" class="group-card">
            <div class="group-head">
              <strong>{{ group.name }}</strong>
              <select
                class="detail-select"
                :value="group.automation"
                :title="$t('groups.automation')"
                @change="setGroupAutomation(group, ($event.target as HTMLSelectElement).value as Automation)"
              >
                <option v-for="mode in ['off', 'suggest', 'prepare']" :key="mode" :value="mode">
                  {{ $t(`groups.modes.${mode}`) }}
                </option>
              </select>
              <button class="ghost" @click="renameGroup(group)">{{ $t("common.rename") }}</button>
              <button class="ghost" @click="deleteGroup(group)">{{ $t("common.delete") }}</button>
            </div>
            <div class="group-members">
              <span v-for="member in group.members" :key="member.person_id" class="member-chip">
                {{ member.name }}
                <button :title="$t('common.remove')" @click="removeMember(group, member.person_id)">×</button>
              </span>
              <select
                v-if="candidates(group).length > 0"
                class="detail-select"
                value=""
                @change="addMember(group, ($event.target as HTMLSelectElement).value)"
              >
                <option value="" disabled>{{ $t("groups.addPerson") }}</option>
                <option v-for="person in candidates(group)" :key="person.id" :value="person.id">{{ person.name }}</option>
              </select>
            </div>
          </div>
          <button class="ghost" @click="newGroup">{{ $t("groups.new") }}</button>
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

.person-link {
  position: relative;
}

.person-link:hover .person-face,
.person-card.drop-target .person-face {
  box-shadow: 0 0 0 3px #6366f1;
}

.person-card.selected .person-face {
  box-shadow: 0 0 0 4px #2563eb;
}

.person-card.drop-target .person-face {
  transform: scale(1.06);
}

.person-check {
  position: absolute;
  right: 4px;
  bottom: 4px;
  width: 26px;
  height: 26px;
  border-radius: 50%;
  border: 2px solid #ffffff;
  background: rgba(17, 24, 39, 0.35);
  color: #ffffff;
  font-size: 14px;
  font-weight: 700;
  display: flex;
  align-items: center;
  justify-content: center;
}

.person-card.selected .person-check {
  background: #2563eb;
}

.people-selected {
  align-self: center;
  font-size: 13px;
  color: #4b5563;
}

.people-hint {
  margin: 0 0 18px;
  font-size: 13px;
  color: #6b7280;
}

.groups-help {
  font-size: 12px;
  color: #6b7280;
  margin: -6px 0 12px;
  max-width: 720px;
}

.group-card {
  border: 1px solid #e5e7eb;
  border-radius: 12px;
  padding: 10px 12px;
  margin-bottom: 10px;
  max-width: 720px;
}

.group-head,
.group-members {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.group-head strong {
  flex: 1;
}

.group-members {
  margin-top: 8px;
}

.member-chip {
  background: #eef2ff;
  border-radius: 999px;
  padding: 2px 4px 2px 10px;
  font-size: 13px;
}

.member-chip button {
  border: none;
  background: none;
  cursor: pointer;
  color: #6b7280;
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
