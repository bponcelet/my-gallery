// Native menu bar. Items act on the global selection (grid selection or the
// asset open in the viewer). Shortcuts without a modifier (., Delete, arrows)
// are handled by the views instead, so they never steal keys from text fields.
// The menu is rebuilt when the language changes (native menus do not react).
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
import { t } from "../i18n";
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

/** Builds and installs the menu bar; returns a function that stops its watchers. */
export async function setupMenu(router: Router, actions: MenuActions): Promise<() => void> {
  const selection = () => [...selectedIds.value];
  const separator = () => PredefinedMenuItem.new({ item: "Separator" });
  const selectionItem = (text: string, action: () => unknown, accelerator?: string) =>
    MenuItem.new({ text, accelerator, action: () => void action(), enabled: false });

  const showLibrary = (mode: LibraryMode) => {
    libraryMode.value = mode;
    router.push("/library");
  };

  const exportItem = await selectionItem(t("menu.export"), () => openExport(selection()), "CmdOrCtrl+Shift+E");
  const exportOriginalItem = await selectionItem(
    t("menu.exportOriginal"),
    () => openExport(selection(), true),
    "CmdOrCtrl+Alt+Shift+E"
  );
  const revealItem = await selectionItem(t("menu.reveal"), () => revealInFolder(selection()[0]), "CmdOrCtrl+Shift+R");
  const albumWithSelectionItem = await selectionItem(
    t("menu.newAlbumWithSelection"),
    async () => {
      const ids = selection();
      const album = await createAlbum();
      if (album) {
        await addToAlbum(album.id, ids);
        router.push(`/album/${album.id}`);
      }
    },
    "CmdOrCtrl+Alt+N"
  );
  const favoriteItem = await selectionItem(t("menu.favorite"), () => toggleFavorite(selection()));
  const rotateRightItem = await selectionItem(t("menu.rotateRight"), () => rotate(selection(), 1), "CmdOrCtrl+R");
  const rotateLeftItem = await selectionItem(t("menu.rotateLeft"), () => rotate(selection(), -1), "CmdOrCtrl+Alt+R");
  const hideItem = await selectionItem(t("menu.hide"), () => setHidden(selection(), true), "CmdOrCtrl+L");
  const adjustDateItem = await selectionItem(t("menu.adjustDate"), () => openAdjustDate(selection()));
  const addToAlbumItem = await selectionItem(t("menu.addToAlbum"), () => openAlbumPicker(selection()));
  const copyPhotoItem = await selectionItem(t("menu.copyPhoto"), actions.copyPhoto, "CmdOrCtrl+Shift+C");
  const offloadItem = await selectionItem(t("menu.offload"), () => setOffload(selection(), true));
  const keepLocalItem = await selectionItem(t("menu.keepLocal"), () => setOffload(selection(), false));
  const selectionItems = [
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
  ];

  const settingsItem = await MenuItem.new({
    text: t("menu.settings"),
    accelerator: "CmdOrCtrl+,",
    action: () => router.push("/settings"),
  });
  const appName = await getName().catch(() => "My Gallery");
  const version = await getVersion().catch(() => "");
  const about = await PredefinedMenuItem.new({
    text: t("menu.about", { name: appName }),
    item: { About: { name: appName, version } },
  });
  const quit = await PredefinedMenuItem.new({
    item: "Quit",
    text: isMac ? t("menu.quit", { name: appName }) : t("menu.exit"),
  });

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
      text: t("menu.file"),
      items: [
        await MenuItem.new({
          text: t("menu.import"),
          accelerator: "CmdOrCtrl+Shift+I",
          action: () => void actions.openImportDialog(),
        }),
        await MenuItem.new({ text: t("menu.importPhotos"), action: () => void chooseApplePhotosLibrary() }),
        await separator(),
        await MenuItem.new({
          text: t("menu.newAlbum"),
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
      text: t("menu.edit"),
      items: [
        await PredefinedMenuItem.new({ item: "Undo" }),
        await PredefinedMenuItem.new({ item: "Redo" }),
        await separator(),
        await PredefinedMenuItem.new({ item: "Cut" }),
        await PredefinedMenuItem.new({ item: "Copy" }),
        await PredefinedMenuItem.new({ item: "Paste" }),
        await MenuItem.new({
          text: t("menu.selectAll"),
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
        await MenuItem.new({ text: t("menu.pastePhoto"), accelerator: "CmdOrCtrl+Shift+V", action: actions.pastePhoto }),
        await separator(),
        await MenuItem.new({
          text: t("menu.find"),
          accelerator: "CmdOrCtrl+F",
          action: () => document.querySelector<HTMLInputElement>("[data-search]")?.focus(),
        }),
      ],
    })
  );

  submenus.push(
    await Submenu.new({
      text: t("menu.image"),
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
    text: t("menu.newestFirst"),
    checked: settings.value.newest_first,
    action: () => void updateSettings({ newest_first: !settings.value.newest_first }),
  });
  const squareItem = await CheckMenuItem.new({
    text: t("menu.square"),
    checked: settings.value.square_thumbnails,
    action: () => void updateSettings({ square_thumbnails: !settings.value.square_thumbnails }),
  });
  submenus.push(
    await Submenu.new({
      text: t("menu.view"),
      items: [
        await MenuItem.new({ text: t("menu.years"), accelerator: "CmdOrCtrl+1", action: () => showLibrary("years") }),
        await MenuItem.new({ text: t("menu.months"), accelerator: "CmdOrCtrl+2", action: () => showLibrary("months") }),
        await MenuItem.new({ text: t("menu.days"), accelerator: "CmdOrCtrl+3", action: () => showLibrary("days") }),
        await MenuItem.new({ text: t("menu.allPhotos"), accelerator: "CmdOrCtrl+4", action: () => showLibrary("all") }),
        await separator(),
        newestFirstItem,
        squareItem,
        await separator(),
        await MenuItem.new({ text: t("menu.zoomIn"), accelerator: "CmdOrCtrl+=", action: () => void zoomBy(30) }),
        await MenuItem.new({ text: t("menu.zoomOut"), accelerator: "CmdOrCtrl+-", action: () => void zoomBy(-30) }),
        await separator(),
        await MenuItem.new({ text: t("menu.favorites"), action: () => router.push("/favorites") }),
        await MenuItem.new({ text: t("menu.hidden"), action: () => router.push("/hidden") }),
        await MenuItem.new({ text: t("menu.recentlyDeleted"), action: () => router.push("/deleted") }),
        await separator(),
        await MenuItem.new({
          text: t("menu.fullScreen"),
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
      text: t("menu.window"),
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
      text: t("menu.help"),
      items: [
        await MenuItem.new({
          text: t("menu.shortcuts"),
          accelerator: "CmdOrCtrl+/",
          action: () => (dialogs.shortcuts = true),
        }),
        ...(isMac ? [] : [await separator(), about]),
      ],
    })
  );

  const menu = await Menu.new({ items: submenus });
  await menu.setAsAppMenu();

  const stopSelection = watch(
    selectedIds,
    (ids) => {
      for (const menuItem of selectionItems) {
        void menuItem.setEnabled(ids.length > 0);
      }
    },
    { immediate: true }
  );
  const stopChecks = watch(
    () => [settings.value.newest_first, settings.value.square_thumbnails],
    ([newestFirst, square]) => {
      void newestFirstItem.setChecked(newestFirst);
      void squareItem.setChecked(square);
    }
  );
  return () => {
    stopSelection();
    stopChecks();
  };
}
