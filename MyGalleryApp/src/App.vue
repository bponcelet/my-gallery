<script setup lang="ts">
import AppShell from "./components/AppShell.vue";
</script>

<template>
  <AppShell>
    <!-- Photo views are keyed by path so each scope starts with fresh state;
         the viewer keeps its instance while stepping through items. -->
    <router-view v-slot="{ Component, route }">
      <component :is="Component" :key="route.meta.scope ? route.path : String(route.name)" />
    </router-view>
  </AppShell>
</template>

<style src="./styles/app.css"></style>
