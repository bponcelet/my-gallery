<script setup lang="ts">
import { chooseApplePhotosLibrary } from "../composables/useActions";
import { useImport } from "../composables/useImport";

const { openImportDialog } = useImport();
</script>

<template>
  <div>
    <header class="topbar">
      <div class="topbar-left">
        <div class="breadcrumb">Library</div>
      </div>
      <div class="topbar-center"></div>
      <div class="topbar-right">
        <button class="ghost" @click="openImportDialog">Import</button>
      </div>
    </header>
    <div class="empty-state">
      <div class="empty-card">
        <h1>Welcome to My Gallery</h1>
        <p class="empty-subtitle">
          Start building your library by adding photos and videos from your computer, a memory card or a drive.
        </p>
        <div class="empty-actions">
          <div class="empty-action">
            <span class="action-icon drag"></span>
            <div>
              <h3>Drag and drop</h3>
              <p>Drop photos, videos or whole folders onto this window.</p>
            </div>
          </div>
          <div class="empty-action">
            <span class="action-icon cloud"></span>
            <div>
              <h3>Coming from Apple Photos?</h3>
              <p>Import a Photos library with its albums, favorites, titles and keywords.</p>
            </div>
          </div>
          <div class="empty-action">
            <span class="action-icon folder"></span>
            <div>
              <h3>Choose Import</h3>
              <p>Use File › Import (Ctrl/⌘ Shift I) to pick folders, including memory cards.</p>
            </div>
          </div>
        </div>
        <div class="empty-buttons">
          <button class="ghost" @click="chooseApplePhotosLibrary">Import from Apple Photos…</button>
          <button class="primary" @click="openImportDialog">Import Photos</button>
        </div>
      </div>
    </div>
  </div>
</template>
