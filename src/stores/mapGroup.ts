// The group of photos picked on the map, shown in a photo grid (/map/photos).
import { ref } from "vue";

export const mapGroup = ref<{ ids: number[]; title: string }>({ ids: [], title: "" });
