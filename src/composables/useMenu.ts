// Native menu bar. Items act on the global selection (grid selection or the
// asset open in the viewer). Shortcuts without a modifier (., Delete, arrows)
// are handled by the views instead, so they never steal keys from text fields.
import { watch } from "vue";
import type { Router } from "vue-router";
import { getName, getVersion } from "@tauri-apps/api/app";
import { CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu } from "@tauri-apps/api/menu";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  chooseApplePhotosLibrary,
  createAlbum,
  addToAlbum,
  dialogs,
  openAdjustDate,
  openAlbumPicker,
  openExport,
  revealInFolder,
  rotate,
  setHidden,
  setOffload,
  toggleFavorite,
} from "./useActions";
import { selectedIds } from "../stores/selection";
import { settings, updateSettings, zoomBy } from "../stores/settings";
import { libraryMode, selectAllRequests, type LibraryMode } from "../stores/view";

const isMac = navigator.userAgent.includes("Mac");

function isEditingText() {
  const element = document.activeElement;
  return element instanceof HTMLInputElement || element instanceof HTMLTextAreaElement;
}

export type MenuActions = {
  openImportDialog: () => Promise<void>;
  copyPhoto: () => void;
  pastePhoto: () => void;
};

export async function setupMenu(router: Router, actions: MenuActions) {
  const selection = () => [...selectedIds.value];
  const separator = () => PredefinedMenuItem.new({ item: "Separator" });
  const item = (text: string, action: () => unknown, accelerator?: string, needsSelection = false) =>
    MenuItem.new({ text, accelerator, action: () => void action(), enabled: !needsSelection }).then(
      (menuItem) => ({ menuItem, needsSelection })
    );

  const showLibrary = (mode: LibraryMode) => {
    libraryMode.value = mode;
    router.push("/library");
  };
  const openSettings = () => router.push("/settings");

  const selectionItems = await Promise.all([
    item("Export…", () => openExport(selection()), "CmdOrCtrl+Shift+E", true),
    item("Export Unmodified Original…", () => openExport(selection(), true), "CmdOrCtrl+Alt+Shift+E", true),
    item("Show in File Manager", () => revealInFolder(selection()[0]), "CmdOrCtrl+Shift+R", true),
    item("New Album with Selection…", async () => {
      const ids = selection();
      const album = await createAlbum();
      if (album) {
        await addToAlbum(album.id, ids);
        router.push(`/album/${album.id}`);
      }
    }, "CmdOrCtrl+Alt+N", true),
    item("Favorite / Unfavorite   .", () => toggleFavorite(selection()), undefined, true),
    item("Rotate Clockwise", () => rotate(selection(), 1), "CmdOrCtrl+R", true),
    item("Rotate Counterclockwise", () => rotate(selection(), -1), "CmdOrCtrl+Alt+R", true),
    item("Hide", () => setHidden(selection(), true), "CmdOrCtrl+L", true),
    item("Adjust Date and Time…", () => openAdjustDate(selection()), undefined, true),
    item("Add to Album…", () => openAlbumPicker(selection()), undefined, true),
    item("Copy Photo", actions.copyPhoto, "CmdOrCtrl+Shift+C", true),
    item("Offload Original", () => setOffload(selection(), true), undefined, true),
    item("Keep Original on This Computer", () => setOffload(selection(), false), undefined, true),
  ]);
  const [
    exportItem,
    exportOriginalItem,
    revealItem,
    albumWithSelectionItem,
    favoriteItem,
    rotateRightItem,
    rotateLeftItem,
    hideItem,
    adjustDateItem,
    addToAlbumItem,
    copyPhotoItem,
    offloadItem,
    keepLocalItem,
  ] = selectionItems.map((entry) => entry.menuItem);

  const settingsItem = await MenuItem.new({
    text: "Settings…",
    accelerator: "CmdOrCtrl+,",
    action: openSettings,
  });
  const appName = await getName().catch(() => "My Gallery");
  const version = await getVersion().catch(() => "");
  const about = await PredefinedMenuItem.new({
    text: `About ${appName}`,
    item: { About: { name: appName, version } },
  });
  const quit = await PredefinedMenuItem.new({ item: "Quit", text: isMac ? `Quit ${appName}` : "Exit" });

  const submenus: Submenu[] = [];
  if (isMac) {
    submenus.push(
      await Submenu.new({
        text: appName,
        items: [
          about,
          await separator(),
          settingsItem,
          await separator(),
          await PredefinedMenuItem.new({ item: "Services" }),
          await separator(),
          await PredefinedMenuItem.new({ item: "Hide" }),
          await PredefinedMenuItem.new({ item: "HideOthers" }),
          await PredefinedMenuItem.new({ item: "ShowAll" }),
          await separator(),
          quit,
        ],
      })
    );
  }

  submenus.push(
    await Submenu.new({
      text: "File",
      items: [
        await MenuItem.new({ text: "Import…", accelerator: "CmdOrCtrl+Shift+I", action: () => void actions.openImportDialog() }),
        await MenuItem.new({ text: "Import from Photos Library…", action: () => void chooseApplePhotosLibrary() }),
        await separator(),
        await MenuItem.new({
          text: "New Album…",
          accelerator: "CmdOrCtrl+N",
          action: async () => {
            const album = await createAlbum();
            if (album) router.push(`/album/${album.id}`);
          },
        }),
        albumWithSelectionItem,
        await separator(),
        exportItem,
        exportOriginalItem,
        revealItem,
        ...(isMac ? [] : [await separator(), settingsItem, await separator(), quit]),
      ],
    })
  );

  submenus.push(
    await Submenu.new({
      text: "Edit",
      items: [
        await PredefinedMenuItem.new({ item: "Undo" }),
        await PredefinedMenuItem.new({ item: "Redo" }),
        await separator(),
        await PredefinedMenuItem.new({ item: "Cut" }),
        await PredefinedMenuItem.new({ item: "Copy" }),
        await PredefinedMenuItem.new({ item: "Paste" }),
        await MenuItem.new({
          text: "Select All",
          accelerator: "CmdOrCtrl+A",
          action: () => {
            if (isEditingText()) {
              (document.activeElement as HTMLInputElement).select();
            } else {
              selectAllRequests.value += 1;
            }
          },
        }),
        await separator(),
        copyPhotoItem,
        await MenuItem.new({ text: "Paste Photo", accelerator: "CmdOrCtrl+Shift+V", action: actions.pastePhoto }),
        await separator(),
        await MenuItem.new({
          text: "Find",
          accelerator: "CmdOrCtrl+F",
          action: () => document.querySelector<HTMLInputElement>("[data-search]")?.focus(),
        }),
      ],
    })
  );

  submenus.push(
    await Submenu.new({
      text: "Image",
      items: [
        favoriteItem,
        rotateRightItem,
        rotateLeftItem,
        await separator(),
        adjustDateItem,
        addToAlbumItem,
        await separator(),
        offloadItem,
        keepLocalItem,
        await separator(),
        hideItem,
      ],
    })
  );

  const newestFirstItem = await CheckMenuItem.new({
    text: "Newest First",
    checked: settings.value.newest_first,
    action: () => void updateSettings({ newest_first: !settings.value.newest_first }),
  });
  const squareItem = await CheckMenuItem.new({
    text: "Square Thumbnails",
    checked: settings.value.square_thumbnails,
    action: () => void updateSettings({ square_thumbnails: !settings.value.square_thumbnails }),
  });
  submenus.push(
    await Submenu.new({
      text: "View",
      items: [
        await MenuItem.new({ text: "Years", accelerator: "CmdOrCtrl+1", action: () => showLibrary("years") }),
        await MenuItem.new({ text: "Months", accelerator: "CmdOrCtrl+2", action: () => showLibrary("months") }),
        await MenuItem.new({ text: "Days", accelerator: "CmdOrCtrl+3", action: () => showLibrary("days") }),
        await MenuItem.new({ text: "All Photos", accelerator: "CmdOrCtrl+4", action: () => showLibrary("all") }),
        await separator(),
        newestFirstItem,
        squareItem,
        await separator(),
        await MenuItem.new({ text: "Zoom In", accelerator: "CmdOrCtrl+=", action: () => void zoomBy(30) }),
        await MenuItem.new({ text: "Zoom Out", accelerator: "CmdOrCtrl+-", action: () => void zoomBy(-30) }),
        await separator(),
        await MenuItem.new({ text: "Favorites", action: () => router.push("/favorites") }),
        await MenuItem.new({ text: "Hidden", action: () => router.push("/hidden") }),
        await MenuItem.new({ text: "Recently Deleted", action: () => router.push("/deleted") }),
        await separator(),
        await MenuItem.new({
          text: "Toggle Full Screen",
          accelerator: isMac ? "Ctrl+Cmd+F" : "F11",
          action: async () => {
            const window = getCurrentWindow();
            await window.setFullscreen(!(await window.isFullscreen()));
          },
        }),
      ],
    })
  );

  submenus.push(
    await Submenu.new({
      text: "Window",
      items: [
        await PredefinedMenuItem.new({ item: "Minimize" }),
        await PredefinedMenuItem.new({ item: "Maximize" }),
        await separator(),
        await PredefinedMenuItem.new({ item: "CloseWindow" }),
      ],
    })
  );

  submenus.push(
    await Submenu.new({
      text: "Help",
      items: [
        await MenuItem.new({
          text: "Keyboard Shortcuts",
          accelerator: "CmdOrCtrl+/",
          action: () => (dialogs.shortcuts = true),
        }),
        ...(isMac ? [] : [await separator(), about]),
      ],
    })
  );

  const menu = await Menu.new({ items: submenus });
  await menu.setAsAppMenu();

  watch(
    selectedIds,
    (ids) => {
      for (const entry of selectionItems) {
        void entry.menuItem.setEnabled(ids.length > 0);
      }
    },
    { immediate: true }
  );
  watch(
    () => [settings.value.newest_first, settings.value.square_thumbnails],
    ([newestFirst, square]) => {
      void newestFirstItem.setChecked(newestFirst);
      void squareItem.setChecked(square);
    }
  );
}
