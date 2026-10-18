// People: faces grouped by the background analysis, named by the user.
import { ref } from "vue";
import { ask } from "@tauri-apps/plugin-dialog";
import { api, type AssetFace, type PersonSummary } from "../api";
import { promptText } from "../composables/useActions";
import { t } from "../i18n";
import { libraryPath, notifyLibraryChanged, requireLibraryPath } from "./library";

export const people = ref<PersonSummary[]>([]);

export async function refreshPeople() {
  if (libraryPath.value) {
    people.value = await api.listPeople(libraryPath.value);
  }
}

async function changed() {
  await refreshPeople();
  await notifyLibraryChanged();
}

/** Names (or renames) a person; offers to merge when the name is taken. */
export async function namePerson(person: PersonSummary): Promise<boolean> {
  const title = person.name ? t("people.renameTitle") : t("people.addNameTitle");
  const name = await promptText(title, person.name ?? "", t("common.ok"));
  if (!name) return false;
  const existing = await api.renamePerson(requireLibraryPath(), person.id, name);
  if (existing !== null) {
    const merge = await ask(t("people.mergeConfirm", { name }), {
      title: t("people.mergeTitle"),
      kind: "info",
      okLabel: t("people.merge"),
      cancelLabel: t("common.cancel"),
    });
    if (!merge) return false;
    await api.mergePeople(requireLibraryPath(), [person.id], existing);
  }
  await changed();
  return true;
}

/** Asks for a birthday (a date; clearing the field removes it). */
export async function editBirthday(person: PersonSummary) {
  const initial = person.birthday?.startsWith("--") ? `2000${person.birthday.slice(1)}` : (person.birthday ?? "");
  const value = await promptText(t("people.birthdayTitle", { name: person.name ?? "" }), initial, t("common.ok"), {
    inputType: "date",
    allowEmpty: true,
  });
  if (value === null) return;
  await api.setPersonBirthday(requireLibraryPath(), person.id, value || null);
  await changed();
}

export async function setPersonHidden(person: PersonSummary, hidden: boolean) {
  await api.setPersonHidden(requireLibraryPath(), person.id, hidden);
  await changed();
}

/** Names a face in a photo (joins the person with that name, or a new one). */
export async function nameFace(face: AssetFace): Promise<boolean> {
  const name = await promptText(t("people.nameFaceTitle"), face.name ?? "", t("common.ok"));
  if (!name) return false;
  await api.nameFace(requireLibraryPath(), face.id, name);
  await changed();
  return true;
}

/** "Not this person". */
export async function removeFace(face: AssetFace) {
  await api.removeFaceFromPerson(requireLibraryPath(), face.id);
  await changed();
}
