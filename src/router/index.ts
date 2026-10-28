import { createRouter, createWebHashHistory } from "vue-router";
import { rememberRoute } from "../stores/view";
import DetailView from "../views/DetailView.vue";
import DuplicatesView from "../views/DuplicatesView.vue";
import EmptyView from "../views/EmptyView.vue";
import EventsView from "../views/EventsView.vue";
import ImportsView from "../views/ImportsView.vue";
import ImportView from "../views/ImportView.vue";
import PeopleView from "../views/PeopleView.vue";
import PhotosView from "../views/PhotosView.vue";
import SettingsView from "../views/SettingsView.vue";

const router = createRouter({
  history: createWebHashHistory(),
  routes: [
    { path: "/", redirect: "/library" },
    { path: "/empty", name: "empty", component: EmptyView },
    { path: "/library", name: "library", component: PhotosView, meta: { scope: "library", titleKey: "nav.library" } },
    { path: "/favorites", name: "favorites", component: PhotosView, meta: { scope: "favorites", titleKey: "nav.favorites" } },
    { path: "/videos", name: "videos", component: PhotosView, meta: { scope: "videos", titleKey: "nav.videos" } },
    { path: "/raw", name: "raw", component: PhotosView, meta: { scope: "raw", titleKey: "nav.raw" } },
    { path: "/hidden", name: "hidden", component: PhotosView, meta: { scope: "hidden", titleKey: "nav.hidden" } },
    { path: "/deleted", name: "deleted", component: PhotosView, meta: { scope: "deleted", titleKey: "nav.recentlyDeleted" } },
    { path: "/album/:id", name: "album", component: PhotosView, meta: { scope: "album" } },
    { path: "/imports", name: "imports", component: ImportsView },
    { path: "/events", name: "events", component: EventsView },
    // MapLibre is large: loaded when the map is first opened.
    { path: "/map", name: "map", component: () => import("../views/MapView.vue") },
    // Photos of a group picked on the map.
    { path: "/map/photos", name: "map-photos", component: PhotosView, meta: { scope: "map" } },
    { path: "/events/:id", name: "event", component: PhotosView, meta: { scope: "event" } },
    { path: "/trips/:id", name: "trip", component: PhotosView, meta: { scope: "trip" } },
    { path: "/people", name: "people", component: PeopleView },
    { path: "/duplicates", name: "duplicates", component: DuplicatesView },
    { path: "/people/:id", name: "person", component: PhotosView, meta: { scope: "person" } },
    { path: "/member/:id", name: "member", component: PhotosView, meta: { scope: "member" } },
    { path: "/imports/:id", name: "import-session", component: PhotosView, meta: { scope: "import" } },
    { path: "/detail/:id", name: "detail", component: DetailView },
    { path: "/import", name: "import", component: ImportView },
    { path: "/settings", name: "settings", component: SettingsView },
  ],
});

// Reopen the last view at the next start.
router.afterEach((to) => rememberRoute(to.name, to.fullPath));

export default router;
