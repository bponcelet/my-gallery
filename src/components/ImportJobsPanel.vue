<script setup lang="ts">
import type { ImportJob } from "../api";
import { activeImportJobs, cancelImportJob, pauseImportJob, resumeImportJob } from "../stores/importJobs";

function line(job: ImportJob) {
  if (job.status === "failed") return job.error ?? "";
  if (job.phase === "reading") return "reading";
  return "progress";
}
</script>

<template>
  <div v-if="activeImportJobs.length > 0" class="import-jobs">
    <div v-for="job in activeImportJobs" :key="job.id" class="import-job" :class="job.status">
      <div class="import-job-title" :title="job.source">{{ $t("importJobs.title", { name: job.name }) }}</div>
      <div class="import-job-line">
        <template v-if="line(job) === 'reading'">{{ $t("importJobs.reading") }}</template>
        <template v-else-if="line(job) === 'progress'">
          {{ $t(`importJobs.status.${job.status}`) }}
          <template v-if="job.total"> · {{ $t("importJobs.progress", { done: job.done, total: job.total }) }}</template>
        </template>
        <template v-else>{{ $t("importJobs.status.failed") }} · {{ line(job) }}</template>
      </div>
      <progress v-if="job.total" :value="job.done" :max="job.total"></progress>
      <div class="import-job-actions">
        <button v-if="job.status === 'running' || job.status === 'queued'" class="link" @click="pauseImportJob(job)">
          {{ $t("common.pause") }}
        </button>
        <button v-else class="link" @click="resumeImportJob(job)">
          {{ job.status === "failed" ? $t("importJobs.retry") : $t("common.resume") }}
        </button>
        <button class="link muted" @click="cancelImportJob(job)">{{ $t("common.cancel") }}</button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.import-jobs {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin-bottom: 8px;
}

.import-job {
  background: rgba(255, 255, 255, 0.06);
  border-radius: 10px;
  padding: 8px 10px;
  font-size: 12px;
  color: #cbd5e1;
}

.import-job-title {
  color: #f8fafc;
  font-weight: 600;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.import-job.failed .import-job-line {
  color: #fca5a5;
  overflow-wrap: anywhere;
}

.import-job progress {
  width: 100%;
  height: 6px;
  margin-top: 4px;
}

.import-job-actions {
  display: flex;
  gap: 10px;
  margin-top: 4px;
}

.link {
  border: none;
  background: none;
  padding: 0;
  font-size: 12px;
  color: #a5b4fc;
  cursor: pointer;
}

.link.muted {
  color: #94a3b8;
}
</style>
