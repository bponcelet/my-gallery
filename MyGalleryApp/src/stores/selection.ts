// What the menu bar and keyboard shortcuts act on, and where the viewer
// navigates.
import { ref } from "vue";
import type { AssetQuery } from "../api";

/** Assets selected in the active grid, or the asset open in the viewer. */
export const selectedIds = ref<number[]>([]);

export function setSelection(ids: number[]) {
  selectedIds.value = ids;
}

/** Query of the grid the viewer was opened from (scope, filter, search, sort). */
export const browseQuery = ref<AssetQuery>({ scope: { kind: "library" } });
/** Route to return to when leaving the viewer. */
export const browseReturnPath = ref("/library");
