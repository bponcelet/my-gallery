// Events found by the background analysis; titles are composed here so they
// follow the app language.
import { ref } from "vue";
import { api, type EventSummary } from "../api";
import { promptText } from "../composables/useActions";
import { currentLocale, i18n, t } from "../i18n";
import { libraryPath, notifyLibraryChanged, requireLibraryPath } from "./library";

export const events = ref<EventSummary[]>([]);

export async function refreshEvents() {
  if (libraryPath.value) {
    events.value = await api.listEvents(libraryPath.value);
  }
}

/** Wall-clock date of a capture time (`YYYY-MM-DD…`), ignoring time zones. */
function captureDate(value: string) {
  const [year, month, day] = value.slice(0, 10).split("-").map(Number);
  return new Date(year, (month || 1) - 1, day || 1);
}

/** "12 May 2026", or a range for events over several days. */
export function eventDates(event: EventSummary) {
  const format = new Intl.DateTimeFormat(currentLocale(), { day: "numeric", month: "long", year: "numeric" });
  const start = captureDate(event.start_at);
  const end = captureDate(event.end_at);
  return start.getTime() === end.getTime() ? format.format(start) : format.formatRange(start, end);
}

function kindLabel(kind: string | null) {
  const key = `events.kinds.${kind}`;
  return kind && i18n.global.te(key) ? t(key) : "";
}

/** User title, else "Beach · Gili Trawangan", the kind, the place or the date. */
export function eventTitle(event: EventSummary) {
  if (event.title) return event.title;
  const kind = kindLabel(event.kind);
  if (kind && event.place_name) return t("events.kindAtPlace", { kind, place: event.place_name });
  return kind || event.place_name || eventDates(event);
}

/** "With Emma, Leo and 2 others". */
export function eventPeople(event: EventSummary) {
  if (event.people.length === 0) return "";
  const shown = event.people.slice(0, 3);
  const names = new Intl.ListFormat(currentLocale(), { type: "conjunction" }).format(shown);
  return t("events.with", { names });
}

export async function renameEvent(event: EventSummary) {
  const title = await promptText(t("events.renameTitle"), eventTitle(event), t("common.ok"));
  if (title === null) return;
  await api.renameEvent(requireLibraryPath(), event.id, title);
  await refreshEvents();
  await notifyLibraryChanged();
}

export async function resetEventTitle(event: EventSummary) {
  await api.renameEvent(requireLibraryPath(), event.id, null);
  await refreshEvents();
}
