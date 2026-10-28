// The family library this library belongs to: its folder and members.
import { ref } from "vue";
import { api, type FamilyStatus } from "../api";
import { libraryPath } from "./library";

export const family = ref<FamilyStatus | null>(null);

export async function refreshFamily() {
  if (!libraryPath.value) return;
  family.value = await api.familyStatus(libraryPath.value);
}
