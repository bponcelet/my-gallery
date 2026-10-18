// Sharing: the Share dialog request, groups of people and suggestions.
// The app prepares files and opens the share sheet or a folder; the user
// always chooses the chat and sends.
import { reactive, ref } from "vue";
import { ask, open } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { api, type Automation, type PersonGroup, type ShareSuggestion } from "../api";
import { promptText, showNotice, trackProgress } from "../composables/useActions";
import { currentLocale, t } from "../i18n";
import { libraryPath, requireLibraryPath } from "./library";

/** WhatsApp sends at most this many photos and videos at once. */
export const MAX_MESSAGE_ITEMS = 100;

export const groups = ref<PersonGroup[]>([]);
export const suggestions = ref<ShareSuggestion[]>([]);

export const shareRequest = reactive({
  open: false,
  ids: [] as number[],
  title: "",
  subtitle: "",
  /** Suggestion being shared (only its group's photos by default). */
  suggestion: null as ShareSuggestion | null,
});

export async function refreshSharing() {
  if (!libraryPath.value) return;
  [groups.value, suggestions.value] = await Promise.all([
    api.listGroups(libraryPath.value),
    api.listShareSuggestions(libraryPath.value),
  ]);
}

export function openShare(ids: number[], title: string, subtitle = "", suggestion: ShareSuggestion | null = null) {
  Object.assign(shareRequest, { open: true, ids, title, subtitle, suggestion });
}

export function closeShare() {
  shareRequest.open = false;
}

async function markShared(suggestion: ShareSuggestion | null) {
  if (!suggestion) return;
  await api.closeShareSuggestion(requireLibraryPath(), suggestion.event_id, suggestion.group_id, "shared");
  await refreshSharing();
}

/** Resized copies, then the system share sheet (WhatsApp) or their folder. */
export async function shareToMessaging(ids: number[], title: string, suggestion: ShareSuggestion | null, usePrepared: boolean) {
  const prepared =
    usePrepared && suggestion?.prepared_folder ? await api.preparedShare(suggestion.prepared_folder) : null;
  const pack =
    prepared ?? (await trackProgress(t("share.preparing"), "share", () => api.prepareShare(requireLibraryPath(), ids)));
  const method = await api.shareFiles(title, pack);
  const hint = method === "share_sheet" ? t("share.pickWhatsApp") : t("share.dragFromFolder");
  const large = pack.large_videos.length > 0 ? ` ${t("share.largeVideos", { names: pack.large_videos.join(", ") })}` : "";
  showNotice(`${hint}${large}`);
  await markShared(suggestion);
}

/** Full-quality copies with an HTML gallery, in a folder the user picks. */
export async function exportToDrive(ids: number[], title: string, subtitle: string, suggestion: ShareSuggestion | null) {
  const destination = await open({ directory: true, multiple: false, title: t("share.pickDrive") });
  if (!destination || Array.isArray(destination)) return;
  const folder = await trackProgress(t("share.exporting"), "gallery", () =>
    api.exportGallery(requireLibraryPath(), ids, destination, {
      title,
      subtitle,
      count: t("common.items", ids.length),
      download: t("share.gallery.download"),
      close: t("common.close"),
      previous: t("share.gallery.previous"),
      next: t("share.gallery.next"),
      language: currentLocale(),
    })
  );
  showNotice(t("share.exported", { folder }));
  void revealItemInDir(`${folder}/index.html`);
  await markShared(suggestion);
}

export async function dismissSuggestion(suggestion: ShareSuggestion) {
  await api.closeShareSuggestion(requireLibraryPath(), suggestion.event_id, suggestion.group_id, "dismissed");
  await refreshSharing();
}

// --- Groups ---------------------------------------------------------------------

export async function newGroup() {
  const name = await promptText(t("groups.newTitle"), "", t("common.create"));
  if (!name) return;
  try {
    await api.createGroup(requireLibraryPath(), name);
  } catch (error) {
    showNotice(String(error));
  }
  await refreshSharing();
}

export async function renameGroup(group: PersonGroup) {
  const name = await promptText(t("groups.renameTitle"), group.name, t("common.rename"));
  if (!name) return;
  await api.renameGroup(requireLibraryPath(), group.id, name);
  await refreshSharing();
}

export async function deleteGroup(group: PersonGroup) {
  const confirmed = await ask(t("groups.deleteConfirm", { name: group.name }), {
    title: t("groups.deleteTitle"),
    kind: "warning",
    okLabel: t("common.delete"),
    cancelLabel: t("common.cancel"),
  });
  if (!confirmed) return;
  await api.deleteGroup(requireLibraryPath(), group.id);
  await refreshSharing();
}

export async function setGroupMembers(group: PersonGroup, personIds: number[]) {
  await api.setGroupMembers(requireLibraryPath(), group.id, personIds);
  await refreshSharing();
}

export async function setGroupAutomation(group: PersonGroup, automation: Automation) {
  await api.setGroupAutomation(requireLibraryPath(), group.id, automation);
  await refreshSharing();
}
