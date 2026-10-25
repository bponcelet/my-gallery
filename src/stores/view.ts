// View state shared between the menu bar and the photo views.
import { ref, watch } from "vue";

export type LibraryMode = "years" | "months" | "days" | "all";

const MODES: LibraryMode[] = ["years", "months", "days", "all"];
const MODE_KEY = "library-mode";
const ROUTE_KEY = "last-route";

function stored(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function store(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    // Storage unavailable: not remembered after a restart.
  }
}

/** Library presentation (Years / Months / Days / All Photos), kept across restarts. */
export const libraryMode = ref<LibraryMode>(
  MODES.find((mode) => mode === stored(MODE_KEY)) ?? "all"
);
watch(libraryMode, (mode) => store(MODE_KEY, mode));

/** Views reopened at startup (others, like a photo or Settings, are not). */
const REOPENED = ["library", "favorites", "videos", "raw", "album", "events", "event", "trip", "people", "person", "map", "duplicates"];

export function rememberRoute(name: string | symbol | null | undefined, fullPath: string) {
  if (typeof name === "string" && REOPENED.includes(name)) store(ROUTE_KEY, fullPath);
}

/** Read before the router's first navigation records the default view. */
const lastRoute = stored(ROUTE_KEY);

/** The view to open at startup: the last one, or the library. */
export function startRoute() {
  return lastRoute ?? "/library";
}

/** Incremented when the menu asks the active grid to select everything. */
export const selectAllRequests = ref(0);
