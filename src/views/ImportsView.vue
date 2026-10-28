<script setup lang="ts">
import { ref, watch } from "vue";
import { api, fileSrc, type ImportSummary } from "../api";
import { formatDate } from "../format";
import { libraryPath, libraryVersion } from "../stores/library";

const sessions = ref<ImportSummary[]>([]);

async function load() {
  if (libraryPath.value) {
    sessions.value = await api.listImports(libraryPath.value);
  }
}

watch([libraryPath, libraryVersion], load, { immediate: true });
</script>

<template>
  <div class="library-view">
    <header class="topbar">
      <div class="topbar-left">
        <div class="breadcrumb">{{ $t("importsView.title") }}</div>
        <div class="import-subtitle">{{ $t("importsView.subtitle") }}</div>
      </div>
      <div class="topbar-center"></div>
      <div class="topbar-right"></div>
    </header>
    <p v-if="sessions.length === 0" class="settings-subtitle">
      {{ $t("importsView.empty") }}
    </p>
    <div class="sessions">
      <router-link v-for="session in sessions" :key="session.id" :to="`/imports/${session.id}`" class="session">
        <img v-if="session.cover_path" :src="fileSrc(session.cover_path)" alt="" loading="lazy" />
        <div v-else class="session-empty"></div>
        <div>
          <strong>{{ formatDate(session.started_at) || $t("common.unknownDate") }}</strong>
          <span>{{ $t("common.items", session.asset_count) }}</span>
        </div>
      </router-link>
    </div>
  </div>
</template>

<style scoped>
.sessions {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(280px, 1fr));
  gap: 14px;
}

.session {
  display: flex;
  gap: 12px;
  align-items: center;
  padding: 10px;
  border-radius: 14px;
  background: #ffffff;
  border: 1px solid #e5e7eb;
  color: inherit;
  text-decoration: none;
}

.session:hover {
  border-color: #c7d2fe;
}

.session img,
.session-empty {
  width: 72px;
  height: 72px;
  border-radius: 10px;
  object-fit: cover;
  background: #e2e8f0;
}

.session div {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.session span {
  font-size: 12px;
  color: #6b7280;
}
</style>
