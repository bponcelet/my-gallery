// View state shared between the menu bar and the photo views.
import { ref } from "vue";

export type LibraryMode = "years" | "months" | "days" | "all";

/** Library presentation (Years / Months / Days / All Photos), kept while navigating. */
export const libraryMode = ref<LibraryMode>("all");

/** Incremented when the menu asks the active grid to select everything. */
export const selectAllRequests = ref(0);
