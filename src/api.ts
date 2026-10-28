// Typed wrappers around the Rust commands (src-tauri/src/commands.rs).
import { convertFileSrc, invoke } from "@tauri-apps/api/core";

export type MediaType = "image" | "video";

export type AssetScope =
  | { kind: "library" }
  | { kind: "album"; album_id: number }
  | { kind: "favorites" }
  | { kind: "videos" }
  | { kind: "raw" }
  | { kind: "hidden" }
  | { kind: "deleted" }
  | { kind: "import"; import_id: number }
  | { kind: "person"; person_id: number }
  | { kind: "event"; event_id: number }
  | { kind: "trip"; trip_id: number }
  | { kind: "member"; member_id: number };

export type MediaFilter = "all" | "favorites" | "photos" | "videos" | "offloaded" | "not_backed_up";

export type AssetQuery = {
  scope: AssetScope;
  filter?: MediaFilter;
  search?: string | null;
  newest_first?: boolean;
  /** Only these items (e.g. a group of photos picked on the map). */
  only_ids?: number[] | null;
};

export type Granularity = "year" | "month" | "day";

/** A thumbnail of a Years/Months card, for its hover preview. */
export type TimelineSample = { thumb_path: string; thumb_version: number };

export type AssetTile = {
  id: number;
  file_name: string;
  media_type: MediaType;
  thumb_path: string | null;
  thumb_version: number;
  favorite: boolean;
  duration: number | null;
  offloaded: boolean;
  backed_up: boolean;
};

export type AssetSummary = {
  id: number;
  media_type: MediaType;
  format: string | null;
  original_path: string;
  display_path: string;
  file_name: string;
  file_size: number | null;
  imported_at: string | null;
  thumb_path: string | null;
  thumb_version: number;
  width: number | null;
  height: number | null;
  duration: number | null;
  captured_at: string | null;
  camera_make: string | null;
  camera_model: string | null;
  lens_model: string | null;
  f_number: number | null;
  exposure_time: number | null;
  iso: number | null;
  focal_length: number | null;
  deleted_at: string | null;
  favorite: boolean;
  hidden: boolean;
  rotation: number;
  title: string | null;
  caption: string | null;
  keywords: string[];
  is_referenced: boolean;
  offloaded: boolean;
  offload_requested: boolean;
  copies: Array<{ target_name: string; verified_at: string | null }>;
  latitude: number | null;
  longitude: number | null;
  place_name: string | null;
  country_code: string | null;
  /** Family member who shared the item. */
  added_by: string | null;
  /** False when the display image must be fetched first (`prepareDisplay`). */
  display_ready: boolean;
};

export type TargetStatus = {
  id: number;
  name: string;
  kind: string;
  location: string;
  enabled: boolean;
  online: boolean;
  offline_reason: string | null;
  verified: number;
  total: number;
  last_sync_at: string | null;
  last_error: string | null;
};

export type SyncStatus = {
  running: boolean;
  phase: "verify" | "backup" | "share" | "receive" | "snapshot" | "offload" | "recall" | "idle" | "";
  target: string | null;
  done: number;
  total: number;
  current: string | null;
  last_run_at: string | null;
  last_errors: string[];
};

export type StorageSummary = {
  assets: number;
  backed_up: number;
  offloaded: number;
  offload_pending: number;
  recall_pending: number;
  local_bytes: number;
};

export type AssetNeighbors = {
  index: number | null;
  previous: number | null;
  next: number | null;
};

export type TimelineGroup = {
  key: string;
  count: number;
  start_index: number;
  cover_path: string | null;
  cover_version: number;
};

export type AlbumSummary = {
  id: number;
  name: string;
  asset_count: number;
  created_at: string | null;
};

export type ImportSummary = {
  id: number;
  started_at: string | null;
  asset_count: number;
  cover_path: string | null;
};

export type LibraryInit = {
  path: string;
  asset_count: number;
};

export type Settings = {
  copy_files_on_import: boolean;
  deleted_retention_days: number;
  newest_first: boolean;
  square_thumbnails: boolean;
  tile_size: number;
  autoplay_videos: boolean;
  /** `system`, `en` or `fr`. */
  language: string;
  analysis_paused: boolean;
  analyze_on_battery: boolean;
  content_search: boolean;
  people: boolean;
  /** Space for originals on this computer in GB (0: no limit). */
  local_originals_gb: number;
};

export type FamilyMember = {
  id: number;
  name: string;
  is_me: boolean;
  items: number;
};

export type FamilyStatus = {
  joined: boolean;
  name: string | null;
  folder: string | null;
  online: boolean;
  offline_reason: string | null;
  members: FamilyMember[];
  /** Items of this library not shared yet (waiting for their backup). */
  waiting: number;
  last_exchange_at: string | null;
};

export type PersonSummary = {
  id: number;
  name: string | null;
  face_count: number;
  asset_count: number;
  crop_path: string | null;
  hidden: boolean;
  /** `YYYY-MM-DD`, or `--MM-DD` when the year is unknown. */
  birthday: string | null;
};

export type DuplicateItem = {
  id: number;
  file_name: string;
  media_type: MediaType;
  format: string | null;
  width: number | null;
  height: number | null;
  file_size: number | null;
  duration: number | null;
  captured_at: string | null;
  favorite: boolean;
  thumb_path: string | null;
  thumb_version: number;
};

export type DuplicateSet = {
  /** `copies`: the same shot in another format, size or file; `shots`: separate near-identical shots. */
  kind: "copies" | "shots";
  /** The suggested item to keep first. */
  items: DuplicateItem[];
};

export type EventSummary = {
  id: number;
  /** User title; otherwise composed from kind, place and date. */
  title: string | null;
  kind: string | null;
  place_name: string | null;
  country_code: string | null;
  start_at: string;
  end_at: string;
  asset_count: number;
  cover_path: string | null;
  cover_version: number;
  /** Named people in the event, most present first. */
  people: string[];
  /** A person of the event whose birthday falls on its dates. */
  birthday_of: string | null;
  /** Edited by the user (kept as is by rebuilds). */
  manual: boolean;
};

export type TripSummary = {
  id: number;
  /** User title; otherwise "Weekend in …" / "Trip to …". */
  title: string | null;
  place_name: string | null;
  country_code: string | null;
  start_at: string;
  end_at: string;
  asset_count: number;
  event_count: number;
  cover_path: string | null;
  cover_version: number;
};

export type SharePack = {
  folder: string;
  files: string[];
  total_bytes: number;
  /** Videos that may be too large for messaging apps. */
  large_videos: string[];
  failed: string[];
};

/** `share_sheet` (Windows share window) or `folder` (opened for dragging). */
export type ShareMethod = "share_sheet" | "folder";

export type GalleryText = {
  title: string;
  subtitle: string;
  count: string;
  download: string;
  close: string;
  previous: string;
  next: string;
  language: string;
};

export type Automation = "off" | "suggest" | "prepare";

export type PersonGroup = {
  id: number;
  name: string;
  automation: Automation;
  members: Array<{ person_id: number; name: string }>;
};

export type ShareSuggestion = {
  event_id: number;
  group_id: number;
  group_name: string;
  /** `new`, or `prepared` (files ready in `prepared_folder`). */
  status: string;
  prepared_folder: string | null;
  asset_count: number;
};

export type AssetFace = {
  id: number;
  person_id: number | null;
  name: string | null;
  /** Box in 0–1 coordinates of the displayed image. */
  x: number;
  y: number;
  width: number;
  height: number;
  crop_path: string | null;
};

export type AnalysisStatus = {
  state: "idle" | "running" | "paused" | "on_battery";
  /** `places` or an analyzer kind. */
  task: string | null;
  done: number;
  total: number;
  /** Items waiting for analysis (while idle or paused). */
  pending: number;
  /** Items updated by the last run. */
  changed: number;
  last_run_at: string | null;
  last_error: string | null;
};

export type ModelInfo = {
  id: string;
  name: string;
  feature: string;
  size: number;
  license: string;
  license_url: string;
  installed: boolean;
  downloading: boolean;
};

export type ModelProgress = { id: string; done: number; total: number };

export type ScannedAsset = {
  source_path: string;
  file_name: string;
  media_type: MediaType;
  sha256: string;
  size_bytes: number;
  modified: string | null;
  preview_path: string;
};

export type ScanTotals = {
  files_scanned: number;
  already_imported: number;
  new_assets: number;
};

export type ImportScanResult = {
  already_imported: ScannedAsset[];
  new_assets: ScannedAsset[];
  totals: ScanTotals;
};

export type ScanProgress = {
  files_scanned: number;
};

export type ImportCandidate = {
  source_path: string;
  sha256: string;
  media_type: MediaType;
};

export type ImportOptions = {
  album_id: number | null;
  albums_from_folders: boolean;
};

export type ImportStatus = {
  import_id: number;
  status: "running" | "success" | "failed";
  files_scanned: number;
  files_imported: number;
  duplicates_skipped: number;
  errors: string[];
};

export type ThumbnailRequest = {
  id: number;
  media_type: MediaType;
  original_path: string;
};

export type DateAdjustment =
  | { kind: "set"; value: string }
  | { kind: "shift"; seconds: number };

export type ExportOptions = {
  destination: string;
  kind: "original" | "current";
  format: "jpeg" | "png";
  max_edge: number | null;
  quality: number;
  naming: { kind: "original" } | { kind: "title" } | { kind: "sequential"; prefix: string };
  subfolders: "none" | "by_month";
};

export type TaskProgress = {
  task: string;
  done: number;
  total: number;
};

export type TaskReport = {
  succeeded: number;
  /** Items intentionally not processed (e.g. already in the library). */
  skipped: number;
  failed: string[];
};

export type PhotosLibrarySummary = {
  name: string;
  photos: number;
  videos: number;
  albums: number;
  favorites: number;
  hidden: number;
  trashed: number;
  unavailable: number;
  has_metadata: boolean;
};

/** A photo with GPS coordinates, for the map. */
export type LocatedAsset = {
  id: number;
  latitude: number;
  longitude: number;
  thumb_path: string | null;
  thumb_version: number;
  media_type: MediaType;
  captured_at: string | null;
  place_name: string | null;
  country_code: string | null;
};

/** A background import saved in the library (resumes after a restart). */
export type ImportJob = {
  id: number;
  kind: string;
  source: string;
  name: string;
  status: "queued" | "running" | "paused" | "done" | "failed" | "cancelled";
  /** `reading` while the source is read, then `importing`. */
  phase: string | null;
  total: number;
  done: number;
  imported: number;
  skipped: number;
  failed: number;
  errors: string[];
  error: string | null;
  created_at: string;
  finished_at: string | null;
};

export type PhotosImportOptions = {
  include_hidden: boolean;
  albums: boolean;
};

/** Stable string identity of a query, for caching and watchers. */
export function queryKey(query: AssetQuery): string {
  const { scope } = query;
  const scopePart =
    scope.kind === "album"
      ? `album:${scope.album_id}`
      : scope.kind === "import"
        ? `import:${scope.import_id}`
        : scope.kind === "person"
          ? `person:${scope.person_id}`
          : scope.kind === "event"
            ? `event:${scope.event_id}`
            : scope.kind === "trip"
              ? `trip:${scope.trip_id}`
              : scope.kind;
  const ids = query.only_ids;
  // Identifies a set of ids without listing them all.
  const idsPart = ids ? `ids:${ids.length}:${ids.reduce((hash, id) => (hash * 31 + id) % 2_147_483_647, 7)}` : "";
  return [scopePart, query.filter ?? "all", query.search ?? "", query.newest_first ? "desc" : "asc", idsPart].join("|");
}

/** Asset-protocol URL for a library file; `version` busts the webview cache. */
export function fileSrc(path: string, version = 0): string {
  const url = convertFileSrc(path);
  return version ? `${url}?v=${version}` : url;
}

export const api = {
  initLibrary: () => invoke<LibraryInit>("init_library"),
  setLibraryPath: (newPath: string) =>
    invoke<LibraryInit>("set_library_path", { newPath }),
  mergeLibrary: (libraryPath: string, sourcePath: string) =>
    invoke<number>("merge_library", { libraryPath, sourcePath }),
  getSettings: () => invoke<Settings>("get_settings"),
  updateSettings: (settings: Settings) => invoke<Settings>("update_settings", { settings }),

  countAssets: (libraryPath: string, query: AssetQuery) =>
    invoke<number>("count_assets", { libraryPath, query }),
  listAssets: (libraryPath: string, query: AssetQuery, offset: number, limit: number) =>
    invoke<AssetTile[]>("list_assets", { libraryPath, query, offset, limit }),
  listLocatedAssets: (libraryPath: string, query: AssetQuery) =>
    invoke<LocatedAsset[]>("list_located_assets", { libraryPath, query }),
  listAssetIds: (libraryPath: string, query: AssetQuery, offset: number, limit: number) =>
    invoke<number[]>("list_asset_ids", { libraryPath, query, offset, limit }),
  getAsset: (libraryPath: string, assetId: number) =>
    invoke<AssetSummary | null>("get_asset", { libraryPath, assetId }),
  getAssetNeighbors: (libraryPath: string, query: AssetQuery, assetId: number) =>
    invoke<AssetNeighbors>("get_asset_neighbors", { libraryPath, query, assetId }),
  /** Up to `limit` thumbnails of a card, evenly spread from its first to its last item. */
  timelineSamples: (libraryPath: string, query: AssetQuery, granularity: Granularity, key: string, limit: number) =>
    invoke<TimelineSample[]>("timeline_samples", { libraryPath, query, granularity, key, limit }),
  getTimeline: (libraryPath: string, query: AssetQuery, granularity: Granularity, withCovers: boolean) =>
    invoke<TimelineGroup[]>("get_timeline", { libraryPath, query, granularity, withCovers }),
  listImports: (libraryPath: string) =>
    invoke<ImportSummary[]>("list_imports", { libraryPath }),

  listAlbums: (libraryPath: string) =>
    invoke<AlbumSummary[]>("list_albums", { libraryPath }),
  createAlbum: (libraryPath: string, name: string) =>
    invoke<AlbumSummary>("create_album", { libraryPath, name }),
  renameAlbum: (libraryPath: string, albumId: number, name: string) =>
    invoke<void>("rename_album", { libraryPath, albumId, name }),
  deleteAlbum: (libraryPath: string, albumId: number) =>
    invoke<void>("delete_album", { libraryPath, albumId }),
  addAssetsToAlbum: (libraryPath: string, albumId: number, assetIds: number[]) =>
    invoke<number>("add_assets_to_album", { libraryPath, albumId, assetIds }),
  removeAssetsFromAlbum: (libraryPath: string, albumId: number, assetIds: number[]) =>
    invoke<number>("remove_assets_from_album", { libraryPath, albumId, assetIds }),

  deleteAssets: (libraryPath: string, assetIds: number[]) =>
    invoke<void>("delete_assets", { libraryPath, assetIds }),
  restoreAssets: (libraryPath: string, assetIds: number[]) =>
    invoke<void>("restore_assets", { libraryPath, assetIds }),
  purgeDeletedAssets: (libraryPath: string, purgeAll: boolean) =>
    invoke<number>("purge_deleted_assets", { libraryPath, purgeAll }),
  setFavorite: (libraryPath: string, assetIds: number[], favorite: boolean) =>
    invoke<void>("set_favorite", { libraryPath, assetIds, favorite }),
  setHidden: (libraryPath: string, assetIds: number[], hidden: boolean) =>
    invoke<void>("set_hidden", { libraryPath, assetIds, hidden }),
  rotateAssets: (libraryPath: string, assetIds: number[], quarters: number) =>
    invoke<void>("rotate_assets", { libraryPath, assetIds, quarters }),
  updateAssetInfo: (libraryPath: string, assetId: number, title: string | null, caption: string | null) =>
    invoke<void>("update_asset_info", { libraryPath, assetId, title, caption }),
  setAssetKeywords: (libraryPath: string, assetId: number, keywords: string[]) =>
    invoke<void>("set_asset_keywords", { libraryPath, assetId, keywords }),
  addKeywords: (libraryPath: string, assetIds: number[], keywords: string[]) =>
    invoke<void>("add_keywords", { libraryPath, assetIds, keywords }),
  listKeywords: (libraryPath: string) =>
    invoke<string[]>("list_keywords", { libraryPath }),
  adjustDates: (libraryPath: string, assetIds: number[], adjustment: DateAdjustment) =>
    invoke<void>("adjust_dates", { libraryPath, assetIds, adjustment }),

  scanImportSources: (libraryPath: string, sources: string[]) =>
    invoke<ImportScanResult>("scan_import_sources", { libraryPath, sources }),
  importSelectedAssets: (libraryPath: string, assets: ImportCandidate[], options: ImportOptions) =>
    invoke<number>("import_selected_assets", { libraryPath, assets, options }),
  getImportStatus: (importId: number) =>
    invoke<ImportStatus>("get_import_status", { importId }),
  importClipboardImage: (libraryPath: string, bytes: Uint8Array) =>
    invoke<number>("import_clipboard_image", { libraryPath, bytes: Array.from(bytes) }),

  pendingThumbnails: (libraryPath: string, limit: number) =>
    invoke<ThumbnailRequest[]>("pending_thumbnails", { libraryPath, limit }),
  saveGeneratedThumbnail: (
    libraryPath: string,
    assetId: number,
    bytes: Uint8Array,
    width: number | null,
    height: number | null,
    duration: number | null
  ) =>
    invoke<void>("save_generated_thumbnail", {
      libraryPath,
      assetId,
      bytes: Array.from(bytes),
      width,
      height,
      duration,
    }),
  reportThumbnailFailure: (libraryPath: string, assetId: number) =>
    invoke<void>("report_thumbnail_failure", { libraryPath, assetId }),
  rebuildThumbnails: (libraryPath: string) =>
    invoke<TaskReport>("rebuild_thumbnails", { libraryPath }),
  exportAssets: (libraryPath: string, assetIds: number[], options: ExportOptions) =>
    invoke<TaskReport>("export_assets", { libraryPath, assetIds, options }),

  listStorageTargets: (libraryPath: string) =>
    invoke<TargetStatus[]>("list_storage_targets", { libraryPath }),
  addStorageTarget: (libraryPath: string, name: string, location: string) =>
    invoke<void>("add_storage_target", { libraryPath, name, location }),
  updateStorageTarget: (libraryPath: string, targetId: number, changes: { name?: string; enabled?: boolean }) =>
    invoke<void>("update_storage_target", { libraryPath, targetId, name: changes.name ?? null, enabled: changes.enabled ?? null }),
  removeStorageTarget: (libraryPath: string, targetId: number) =>
    invoke<void>("remove_storage_target", { libraryPath, targetId }),
  syncNow: () => invoke<void>("sync_now"),
  getSyncStatus: () => invoke<SyncStatus>("get_sync_status"),
  getAnalysisStatus: () => invoke<AnalysisStatus>("get_analysis_status"),
  analyzeNow: () => invoke<void>("analyze_now"),
  listAiModels: () => invoke<ModelInfo[]>("list_ai_models"),
  downloadModel: (modelId: string) => invoke<void>("download_model", { modelId }),
  cancelModelDownload: (modelId: string) => invoke<void>("cancel_model_download", { modelId }),
  deleteModel: (modelId: string) => invoke<void>("delete_model", { modelId }),
  listDuplicates: (libraryPath: string) => invoke<DuplicateSet[]>("list_duplicates", { libraryPath }),
  /** Keeps one item of each set; the others go to Recently Deleted. */
  mergeDuplicates: (libraryPath: string, merges: { keep: number; others: number[] }[]) =>
    invoke<void>("merge_duplicates", { libraryPath, merges }),
  /** "Not duplicates": these items are not shown together again. */
  dismissDuplicates: (libraryPath: string, assetIds: number[]) =>
    invoke<void>("dismiss_duplicates", { libraryPath, assetIds }),
  listPeople: (libraryPath: string) => invoke<PersonSummary[]>("list_people", { libraryPath }),
  /** Returns the id of another person with this name (nothing renamed), or null. */
  renamePerson: (libraryPath: string, personId: number, name: string) =>
    invoke<number | null>("rename_person", { libraryPath, personId, name }),
  mergePeople: (libraryPath: string, sourceIds: number[], targetId: number) =>
    invoke<void>("merge_people", { libraryPath, sourceIds, targetId }),
  setPersonHidden: (libraryPath: string, personId: number, hidden: boolean) =>
    invoke<void>("set_person_hidden", { libraryPath, personId, hidden }),
  listAssetFaces: (libraryPath: string, assetId: number) =>
    invoke<AssetFace[]>("list_asset_faces", { libraryPath, assetId }),
  removeFaceFromPerson: (libraryPath: string, faceId: number) =>
    invoke<void>("remove_face_from_person", { libraryPath, faceId }),
  nameFace: (libraryPath: string, faceId: number, name: string) =>
    invoke<number>("name_face", { libraryPath, faceId, name }),
  deleteFaceData: (libraryPath: string) => invoke<Settings>("delete_face_data", { libraryPath }),
  listEvents: (libraryPath: string) => invoke<EventSummary[]>("list_events", { libraryPath }),
  /** `null` restores the automatic title. */
  renameEvent: (libraryPath: string, eventId: number, title: string | null) =>
    invoke<void>("rename_event", { libraryPath, eventId, title }),
  mergeEvents: (libraryPath: string, eventIds: number[]) => invoke<number>("merge_events", { libraryPath, eventIds }),
  splitEvent: (libraryPath: string, eventId: number, firstAssetId: number) =>
    invoke<number>("split_event", { libraryPath, eventId, firstAssetId }),
  removeFromEvent: (libraryPath: string, eventId: number, assetIds: number[]) =>
    invoke<void>("remove_from_event", { libraryPath, eventId, assetIds }),
  listTrips: (libraryPath: string) => invoke<TripSummary[]>("list_trips", { libraryPath }),
  renameTrip: (libraryPath: string, tripId: number, title: string | null) =>
    invoke<void>("rename_trip", { libraryPath, tripId, title }),
  setPersonBirthday: (libraryPath: string, personId: number, birthday: string | null) =>
    invoke<void>("set_person_birthday", { libraryPath, personId, birthday }),
  shareableAssets: (libraryPath: string, assetIds: number[], groupId: number | null) =>
    invoke<number[]>("shareable_assets", { libraryPath, assetIds, groupId }),
  prepareShare: (libraryPath: string, assetIds: number[]) => invoke<SharePack>("prepare_share", { libraryPath, assetIds }),
  shareFiles: (title: string, pack: SharePack) => invoke<ShareMethod>("share_files", { title, pack }),
  exportGallery: (libraryPath: string, assetIds: number[], destination: string, text: GalleryText) =>
    invoke<string>("export_gallery", { libraryPath, assetIds, destination, text }),
  listGroups: (libraryPath: string) => invoke<PersonGroup[]>("list_groups", { libraryPath }),
  createGroup: (libraryPath: string, name: string) => invoke<number>("create_group", { libraryPath, name }),
  renameGroup: (libraryPath: string, groupId: number, name: string) =>
    invoke<void>("rename_group", { libraryPath, groupId, name }),
  deleteGroup: (libraryPath: string, groupId: number) => invoke<void>("delete_group", { libraryPath, groupId }),
  setGroupMembers: (libraryPath: string, groupId: number, personIds: number[]) =>
    invoke<void>("set_group_members", { libraryPath, groupId, personIds }),
  setGroupAutomation: (libraryPath: string, groupId: number, automation: Automation) =>
    invoke<void>("set_group_automation", { libraryPath, groupId, automation }),
  listShareSuggestions: (libraryPath: string) => invoke<ShareSuggestion[]>("list_share_suggestions", { libraryPath }),
  suggestionAssets: (libraryPath: string, eventId: number, groupId: number) =>
    invoke<number[]>("suggestion_assets", { libraryPath, eventId, groupId }),
  preparedShare: (folder: string) => invoke<SharePack | null>("prepared_share", { folder }),
  closeShareSuggestion: (libraryPath: string, eventId: number, groupId: number, status: "shared" | "dismissed") =>
    invoke<void>("close_share_suggestion", { libraryPath, eventId, groupId, status }),
  storageSummary: (libraryPath: string) =>
    invoke<StorageSummary>("storage_summary", { libraryPath }),
  setOffload: (libraryPath: string, assetIds: number[], offload: boolean) =>
    invoke<void>("set_offload", { libraryPath, assetIds, offload }),
  fetchOriginal: (libraryPath: string, assetId: number) =>
    invoke<string>("fetch_original", { libraryPath, assetId }),
  clearOriginalCache: (libraryPath: string) =>
    invoke<void>("clear_original_cache", { libraryPath }),
  prepareDisplay: (libraryPath: string, assetId: number) =>
    invoke<string>("prepare_display", { libraryPath, assetId }),

  familyStatus: (libraryPath: string) => invoke<FamilyStatus>("family_status", { libraryPath }),
  /** Name of the family already set up in a folder, if any. */
  familyInFolder: (folder: string) => invoke<string | null>("family_in_folder", { folder }),
  joinFamily: (libraryPath: string, folder: string, memberName: string, familyName: string) =>
    invoke<FamilyStatus>("join_family", { libraryPath, folder, memberName, familyName }),
  leaveFamily: (libraryPath: string) => invoke<number>("leave_family", { libraryPath }),

  scanPhotosLibrary: (photosPath: string) =>
    invoke<PhotosLibrarySummary>("scan_photos_library", { photosPath }),
  /** Saves the import as a background job and starts it. */
  startPhotosImport: (libraryPath: string, photosPath: string, options: PhotosImportOptions) =>
    invoke<ImportJob>("start_photos_import", { libraryPath, photosPath, options }),
  listImportJobs: (libraryPath: string) => invoke<ImportJob[]>("list_import_jobs", { libraryPath }),
  pauseImportJob: (libraryPath: string, jobId: number) => invoke<void>("pause_import_job", { libraryPath, jobId }),
  resumeImportJob: (libraryPath: string, jobId: number) => invoke<void>("resume_import_job", { libraryPath, jobId }),
  cancelImportJob: (libraryPath: string, jobId: number) => invoke<void>("cancel_import_job", { libraryPath, jobId }),
};
