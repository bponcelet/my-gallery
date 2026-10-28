<script setup lang="ts">
import { chooseApplePhotosLibrary } from "../composables/useActions";
import { useImport } from "../composables/useImport";

const { openImportDialog } = useImport();
</script>

<template>
  <div>
    <header class="topbar">
      <div class="topbar-left">
        <div class="breadcrumb">{{ $t("nav.library") }}</div>
      </div>
      <div class="topbar-center"></div>
      <div class="topbar-right">
        <button class="ghost" @click="openImportDialog">{{ $t("common.import") }}</button>
      </div>
    </header>
    <div class="empty-state">
      <div class="empty-card">
        <h1>{{ $t("welcome.title") }}</h1>
        <p class="empty-subtitle">{{ $t("welcome.subtitle") }}</p>
        <div class="empty-actions">
          <div class="empty-action">
            <span class="action-icon drag"></span>
            <div>
              <h3>{{ $t("welcome.dragTitle") }}</h3>
              <p>{{ $t("welcome.dragText") }}</p>
            </div>
          </div>
          <div class="empty-action">
            <span class="action-icon cloud"></span>
            <div>
              <h3>{{ $t("welcome.appleTitle") }}</h3>
              <p>{{ $t("welcome.appleText") }}</p>
            </div>
          </div>
          <div class="empty-action">
            <span class="action-icon folder"></span>
            <div>
              <h3>{{ $t("welcome.importTitle") }}</h3>
              <p>{{ $t("welcome.importText") }}</p>
            </div>
          </div>
        </div>
        <div class="empty-buttons">
          <button class="ghost" @click="chooseApplePhotosLibrary">{{ $t("welcome.importApple") }}</button>
          <button class="primary" @click="openImportDialog">{{ $t("welcome.importPhotos") }}</button>
        </div>
      </div>
    </div>
  </div>
</template>
