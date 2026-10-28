// Events found by the background analysis; titles are composed here so they
// follow the app language.
import { ref } from "vue";
import { api, type EventSummary, type TripSummary } from "../api";
import { promptText } from "../composables/useActions";
import { currentLocale, i18n, t } from "../i18n";
import { libraryPath, notifyLibraryChanged, requireLibraryPath } from "./library";

export const events = ref<EventSummary[]>([]);
export const trips = ref<TripSummary[]>([]);

export async function refreshEvents() {
  if (libraryPath.value) {
    [events.value, trips.value] = await Promise.all([api.listEvents(libraryPath.value), api.listTrips(libraryPath.value)]);
  }
}

async function changed() {
  await refreshEvents();
  await notifyLibraryChanged();
}

/** Wall-clock date of a capture time (`YYYY-MM-DD…`), ignoring time zones. */
function captureDate(value: string) {
  const [year, month, day] = value.slice(0, 10).split("-").map(Number);
  return new Date(year, (month || 1) - 1, day || 1);
}

/** "12 May 2026", or a range for events over several days. */
export function eventDates(event: { start_at: string; end_at: string }) {
  const format = new Intl.DateTimeFormat(currentLocale(), { day: "numeric", month: "long", year: "numeric" });
  const start = captureDate(event.start_at);
  const end = captureDate(event.end_at);
  return start.getTime() === end.getTime() ? format.format(start) : format.formatRange(start, end);
}

function kindLabel(kind: string | null) {
  const key = `events.kinds.${kind}`;
  return kind && i18n.global.te(key) ? t(key) : "";
}

/** "Anniversaire d’Emma" / "Anniversaire de Léo" in French. */
function birthdayTitle(name: string) {
  const vowel = /^[aeiouyàâäéèêëîïôöùûüœæ]/i.test(name);
  return t(vowel ? "events.birthdayOfVowel" : "events.birthdayOf", { name });
}

/** User title, else a birthday, "Beach · Gili Trawangan", the kind, the place or the date. */
export function eventTitle(event: EventSummary) {
  if (event.title) return event.title;
  if (event.birthday_of) return birthdayTitle(event.birthday_of);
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

function countryName(code: string | null) {
  if (!code) return "";
  try {
    return new Intl.DisplayNames([currentLocale()], { type: "region" }).of(code) ?? code;
  } catch {
    return code;
  }
}

/** At most 3 days, including a Saturday or a Sunday. */
function isWeekend(trip: TripSummary) {
  const start = captureDate(trip.start_at);
  const end = captureDate(trip.end_at);
  const days = Math.round((end.getTime() - start.getTime()) / 86_400_000) + 1;
  if (days > 3) return false;
  for (let day = 0; day < days; day++) {
    const weekday = new Date(start.getFullYear(), start.getMonth(), start.getDate() + day).getDay();
    if (weekday === 0 || weekday === 6) return true;
  }
  return false;
}

/** User title, else "Weekend in Annecy" / "Trip to Indonesia". */
export function tripTitle(trip: TripSummary) {
  if (trip.title) return trip.title;
  const weekend = isWeekend(trip);
  if (trip.place_name) return t(weekend ? "events.weekendInPlace" : "events.tripToPlace", { place: trip.place_name });
  const country = countryName(trip.country_code);
  if (country) return t(weekend ? "events.weekendInCountry" : "events.tripToCountry", { place: country });
  return weekend ? t("events.weekend") : t("events.trip");
}

export async function renameTrip(trip: TripSummary) {
  const title = await promptText(t("events.renameTripTitle"), tripTitle(trip), t("common.ok"));
  if (title === null) return;
  await api.renameTrip(requireLibraryPath(), trip.id, title);
  await refreshEvents();
}

export async function resetTripTitle(trip: TripSummary) {
  await api.renameTrip(requireLibraryPath(), trip.id, null);
  await refreshEvents();
}

/** The event just before (older) or after (newer) this one. */
export function neighborEvent(event: EventSummary, direction: "previous" | "next") {
  const index = events.value.findIndex((item) => item.id === event.id);
  // `events` is newest first.
  return events.value[direction === "previous" ? index + 1 : index - 1];
}

export async function mergeWith(event: EventSummary, direction: "previous" | "next") {
  const other = neighborEvent(event, direction);
  if (!other) return;
  await api.mergeEvents(requireLibraryPath(), [event.id, other.id]);
  await changed();
}

/** Photos from `assetId` on become a new event; returns its id. */
export async function splitEventAt(event: EventSummary, assetId: number) {
  const created = await api.splitEvent(requireLibraryPath(), event.id, assetId);
  await changed();
  return created;
}

export async function removeFromEvent(event: EventSummary, assetIds: number[]) {
  await api.removeFromEvent(requireLibraryPath(), event.id, assetIds);
  await changed();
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
