<script lang="ts">
/** Where the map was left (module state: kept while the app runs, e.g.
 * after opening a photo; `<script setup>` state is per view instance). */
let lastView: { center: [number, number]; zoom: number } | null = null;
</script>

<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, watch } from "vue";
import { useRoute, useRouter } from "vue-router";
import {
  LngLatBounds,
  Map as MapLibreMap,
  Marker,
  NavigationControl,
  setWorkerUrl,
  type ErrorEvent,
  type GeoJSONSource,
  type MapSourceDataEvent,
} from "maplibre-gl";
import "maplibre-gl/dist/maplibre-gl.css";
// MapLibre finds its worker next to its own module, which Vite moves:
// point it to the worker file explicitly (served in dev, copied in builds).
import workerUrl from "maplibre-gl/dist/maplibre-gl-worker.mjs?url";
import { api, fileSrc, type LocatedAsset } from "../api";
import { currentLocale } from "../i18n";
import { libraryPath, libraryVersion } from "../stores/library";
import { browseQuery, browseReturnPath } from "../stores/selection";

/** OpenFreeMap: free OpenStreetMap vector tiles, no account or key. */
const STYLE_URL = "https://tiles.openfreemap.org/styles/liberty";
/** Above this zoom, photos are no longer grouped. */
const CLUSTER_MAX_ZOOM = 16;
/** Photos listed at most in the side panel. */
const PANEL_LIMIT = 500;

setWorkerUrl(workerUrl);

const route = useRoute();
const router = useRouter();
const container = ref<HTMLElement | null>(null);
const map = shallowRef<MapLibreMap | null>(null);
const items = shallowRef<LocatedAsset[]>([]);
const byId = computed(() => new Map(items.value.map((item) => [item.id, item])));
const loading = ref(true);
const offline = ref(false);
/** Photos shown in the side panel (a group, or everything in view). */
const panel = shallowRef<LocatedAsset[] | null>(null);
const panelTitle = ref("");
const markers = new Map<string, Marker>();

function thumbUrl(item: LocatedAsset | undefined) {
  return item?.thumb_path ? fileSrc(item.thumb_path, item.thumb_version) : "";
}

function openPhoto(id: number) {
  browseQuery.value = { scope: { kind: "library" } };
  browseReturnPath.value = "/map";
  void router.push(`/detail/${id}`);
}

function geojson(): GeoJSON.FeatureCollection {
  return {
    type: "FeatureCollection",
    features: items.value.map((item) => ({
      type: "Feature",
      geometry: { type: "Point", coordinates: [item.longitude, item.latitude] },
      properties: { id: item.id },
    })),
  };
}

/** Labels in the app language where the map has them. */
function localizeLabels(instance: MapLibreMap) {
  const locale = currentLocale();
  for (const layer of instance.getStyle().layers ?? []) {
    if (layer.type !== "symbol") continue;
    const field = instance.getLayoutProperty(layer.id, "text-field");
    if (!field || !JSON.stringify(field).includes("name")) continue;
    instance.setLayoutProperty(layer.id, "text-field", [
      "coalesce",
      ["get", `name:${locale}`],
      ["get", "name:latin"],
      ["get", "name"],
    ]);
  }
}

/** MapLibre positions the outer element; the thumbnail is styled inside it. */
function markerElement(cover: LocatedAsset | undefined, count: number, onClick: () => void) {
  const wrapper = document.createElement("div");
  const element = document.createElement("button");
  element.className = "photo-marker";
  wrapper.appendChild(element);
  const src = thumbUrl(cover);
  if (src) {
    const img = document.createElement("img");
    img.src = src;
    img.alt = "";
    img.draggable = false;
    element.appendChild(img);
  }
  if (count > 1) {
    const badge = document.createElement("span");
    badge.className = "photo-marker-count";
    badge.textContent = count > 999 ? `${Math.round(count / 100) / 10}k` : String(count);
    element.appendChild(badge);
  }
  element.addEventListener("click", (event) => {
    event.stopPropagation();
    onClick();
  });
  return wrapper;
}

/** Thumbnails for the groups and photos currently on screen. */
function updateMarkers() {
  const instance = map.value;
  if (!instance || !instance.getSource("photos")) return;
  const source = instance.getSource("photos") as GeoJSONSource;
  const seen = new Set<string>();
  for (const feature of instance.querySourceFeatures("photos")) {
    const props = feature.properties ?? {};
    const isCluster = Boolean(props.cluster);
    const key = isCluster ? `c${props.cluster_id}` : `p${props.id}`;
    if (seen.has(key)) continue;
    seen.add(key);
    if (markers.has(key)) continue;
    const [lng, lat] = (feature.geometry as GeoJSON.Point).coordinates;
    const count = isCluster ? Number(props.point_count) : 1;
    const cover = byId.value.get(Number(isCluster ? props.cover : props.id));
    const onClick = isCluster
      ? () => void openCluster(source, Number(props.cluster_id), [lng, lat], count)
      : () => openPhoto(Number(props.id));
    const marker = new Marker({ element: markerElement(cover, count, onClick) }).setLngLat([lng, lat]).addTo(instance);
    markers.set(key, marker);
  }
  for (const [key, marker] of markers) {
    if (!seen.has(key)) {
      marker.remove();
      markers.delete(key);
    }
  }
}

/** Zooms into a group, or lists its photos when they share one spot. */
async function openCluster(source: GeoJSONSource, clusterId: number, center: [number, number], count: number) {
  const instance = map.value;
  if (!instance) return;
  const zoom = await source.getClusterExpansionZoom(clusterId);
  if (zoom <= CLUSTER_MAX_ZOOM && zoom > instance.getZoom()) {
    instance.easeTo({ center, zoom });
    return;
  }
  const leaves = await source.getClusterLeaves(clusterId, PANEL_LIMIT, 0);
  const ids = leaves.map((leaf) => Number(leaf.properties?.id));
  showPanel(ids.map((id) => byId.value.get(id)).filter((item): item is LocatedAsset => Boolean(item)), count);
}

function showPanel(list: LocatedAsset[], total = list.length) {
  panel.value = list;
  panelTitle.value = String(total);
}

/** Every photo inside the visible part of the map. */
function photosInView() {
  const instance = map.value;
  if (!instance) return;
  const bounds = instance.getBounds();
  const inside = items.value.filter((item) => bounds.contains([item.longitude, item.latitude]));
  showPanel(inside.slice(0, PANEL_LIMIT), inside.length);
}

function fitAll(instance: MapLibreMap) {
  if (items.value.length === 0) return;
  const bounds = new LngLatBounds();
  for (const item of items.value) bounds.extend([item.longitude, item.latitude]);
  instance.fitBounds(bounds, { padding: 80, maxZoom: 12, duration: 0 });
}

function setData() {
  const source = map.value?.getSource("photos") as GeoJSONSource | undefined;
  source?.setData(geojson());
}

async function loadItems() {
  if (!libraryPath.value) return;
  items.value = await api.listLocatedAssets(libraryPath.value, { scope: { kind: "library" } });
  for (const marker of markers.values()) marker.remove();
  markers.clear();
  setData();
}

function focusFromRoute(instance: MapLibreMap) {
  const lat = Number(route.query.lat);
  const lon = Number(route.query.lon);
  if (Number.isFinite(lat) && Number.isFinite(lon) && route.query.lat !== undefined) {
    instance.jumpTo({ center: [lon, lat], zoom: 15 });
    return true;
  }
  return false;
}

onMounted(async () => {
  await loadItems();
  loading.value = false;
  if (!container.value) return;
  const instance = new MapLibreMap({
    container: container.value,
    style: STYLE_URL,
    center: lastView?.center ?? [0, 20],
    zoom: lastView?.zoom ?? 1.5,
    attributionControl: { compact: true },
  });
  instance.addControl(new NavigationControl({ showCompass: false }), "top-right");
  map.value = instance;
  // Offline: the style cannot be downloaded, or the map never finishes loading.
  let loaded = false;
  const loadTimeout = window.setTimeout(() => (offline.value = !loaded), 15_000);
  instance.on("error", (event: ErrorEvent) => {
    console.warn("[map]", event.error?.message ?? event.error);
    const url = (event.error as { url?: string } | undefined)?.url ?? "";
    if (!loaded && url.startsWith(STYLE_URL)) offline.value = true;
  });
  instance.on("load", () => {
    loaded = true;
    window.clearTimeout(loadTimeout);
    offline.value = false;
    localizeLabels(instance);
    instance.addSource("photos", {
      type: "geojson",
      data: geojson(),
      cluster: true,
      clusterRadius: 70,
      clusterMaxZoom: CLUSTER_MAX_ZOOM,
      // The most recent photo of a group is its cover.
      clusterProperties: { cover: ["max", ["get", "id"]] },
    });
    // Invisible layer: makes the source load; thumbnails are HTML markers.
    instance.addLayer({ id: "photos-anchor", type: "circle", source: "photos", paint: { "circle-radius": 0 } });
    if (!focusFromRoute(instance) && !lastView) fitAll(instance);
    updateMarkers();
  });
  instance.on("moveend", updateMarkers);
  instance.on("sourcedata", (event: MapSourceDataEvent) => {
    if (event.sourceId === "photos" && event.isSourceLoaded) updateMarkers();
  });
});

watch(libraryVersion, () => void loadItems());
watch(
  () => [route.query.lat, route.query.lon],
  () => map.value && focusFromRoute(map.value)
);

onBeforeUnmount(() => {
  const instance = map.value;
  if (instance) {
    const center = instance.getCenter();
    lastView = { center: [center.lng, center.lat], zoom: instance.getZoom() };
    instance.remove();
  }
  markers.clear();
});
</script>

<template>
  <div class="library-view grid-view map-view">
    <header class="topbar">
      <div class="topbar-left">
        <div class="breadcrumb">
          {{ $t("map.title") }}
          <span class="breadcrumb-count">{{ $t("common.items", items.length) }}</span>
        </div>
      </div>
      <div class="topbar-center"></div>
      <div class="topbar-right">
        <button class="ghost" :disabled="items.length === 0" @click="map && fitAll(map)">{{ $t("map.showAll") }}</button>
        <button class="primary" :disabled="items.length === 0" @click="photosInView">{{ $t("map.photosInView") }}</button>
      </div>
    </header>
    <div class="map-body">
      <div ref="container" class="map-canvas"></div>
      <div v-if="!loading && items.length === 0" class="map-message">{{ $t("map.none") }}</div>
      <div v-if="offline" class="map-message">{{ $t("map.offline") }}</div>
      <aside v-if="panel" class="map-panel">
        <div class="map-panel-head">
          <strong>{{ $t("map.panelTitle", { n: panelTitle }) }}</strong>
          <button class="ghost" @click="panel = null">{{ $t("common.close") }}</button>
        </div>
        <div class="map-panel-grid">
          <button v-for="item in panel" :key="item.id" class="map-panel-tile" @click="openPhoto(item.id)">
            <img v-if="item.thumb_path" :src="thumbUrl(item)" alt="" loading="lazy" />
          </button>
        </div>
      </aside>
    </div>
  </div>
</template>

<style scoped>
.map-body {
  position: relative;
  flex: 1;
  min-height: 0;
  display: flex;
}

.map-canvas {
  flex: 1;
  min-width: 0;
}

.map-message {
  position: absolute;
  top: 16px;
  left: 50%;
  transform: translateX(-50%);
  background: rgba(17, 24, 39, 0.85);
  color: white;
  padding: 10px 16px;
  border-radius: 10px;
  font-size: 13px;
  max-width: 80%;
  text-align: center;
}

.breadcrumb-count {
  margin-left: 6px;
  font-size: 12px;
  color: #6b7280;
}

.map-panel {
  width: 340px;
  border-left: 1px solid #e5e7eb;
  background: white;
  display: flex;
  flex-direction: column;
  min-height: 0;
}

.map-panel-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 12px 14px;
  border-bottom: 1px solid #e5e7eb;
}

.map-panel-grid {
  flex: 1;
  overflow-y: auto;
  display: grid;
  grid-template-columns: repeat(3, 1fr);
  grid-auto-rows: max-content;
  gap: 3px;
  padding: 6px;
}

.map-panel-tile {
  padding: 0;
  border: 0;
  aspect-ratio: 1;
  background: #e5e7eb;
  cursor: pointer;
  overflow: hidden;
}

.map-panel-tile img {
  width: 100%;
  height: 100%;
  object-fit: cover;
  display: block;
}

:deep(.photo-marker) {
  position: relative;
  width: 58px;
  height: 58px;
  padding: 0;
  border: 3px solid white;
  border-radius: 10px;
  background: #cbd5e1;
  box-shadow: 0 4px 12px rgba(15, 23, 42, 0.35);
  cursor: pointer;
}

:deep(.photo-marker:hover) {
  transform: scale(1.08);
  z-index: 2;
}

:deep(.photo-marker img) {
  width: 100%;
  height: 100%;
  object-fit: cover;
  border-radius: 7px;
  display: block;
}

:deep(.photo-marker-count) {
  position: absolute;
  top: -10px;
  right: -10px;
  min-width: 22px;
  height: 22px;
  padding: 0 6px;
  border-radius: 11px;
  background: #2563eb;
  color: white;
  font-size: 12px;
  font-weight: 700;
  line-height: 22px;
  text-align: center;
  box-shadow: 0 2px 6px rgba(15, 23, 42, 0.3);
}
</style>
