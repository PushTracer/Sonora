import { Channel, invoke } from "@tauri-apps/api/core";
import { publishSpectrum, publishTick } from "./liveBus";

export interface VipInfo {
  status: number;
  vip_type: number;
  label: string;
}

export interface AccountInfo {
  mid: number;
  uname: string;
  face_url: string;
  face_hash: string | null;
  vip: VipInfo;
  updated_at: number;
}

export interface QrSession {
  qrcode_key: string;
  url: string;
  svg: string;
}

export type QrPollStatus =
  | { status: "waiting" }
  | { status: "scanned" }
  | { status: "expired" }
  | { status: "success"; account: AccountInfo };

export interface ColorPalette {
  primary: string;
  secondary: string;
  mesh: [string, string, string, string, string];
  is_light: boolean;
}

export interface FavFolder {
  media_id: number;
  owner_mid: number;
  kind: "created" | "collected" | "season";
  title: string;
  intro: string;
  cover_url: string | null;
  cover_hash: string | null;
  media_count: number;
  is_private: boolean;
  sort_order: number;
  synced_at: number;
}

export interface Track {
  bvid: string;
  aid: number;
  title: string;
  owner_mid: number;
  owner_name: string;
  cover_url: string;
  cover_hash: string | null;
  duration_sec: number;
  page_count: number;
  is_invalid: boolean;
  palette: ColorPalette | null;
  updated_at: number;
}

export interface TrackPart {
  bvid: string;
  cid: number;
  page_num: number;
  part_title: string;
  duration_sec: number;
}

export interface FolderTrackItem {
  track: Track;
  position: number;
  fav_time: number;
}

export interface LocalPlaylist {
  id: string;
  title: string;
  description: string;
  cover_hash: string | null;
  item_count: number;
  is_default?: boolean;
  created_at: number;
  updated_at: number;
}

export interface LocalPlaylistTrackView {
  position: number;
  custom_title: string | null;
  added_at: number;
  cid: number;
  track: Track;
}

export interface ImportPlaylistItem {
  track: Track;
  cid: number;
  custom_title: string | null;
}

export interface FolderPreviewPage {
  items: FolderTrackItem[];
  page: number;
  has_more: boolean;
}

export interface TrackClipSegment {
  start_ms: number;
  end_ms: number;
}

export interface TrackClip {
  track_key: string;
  bvid: string;
  cid: number;
  segments: TrackClipSegment[];
  updated_at: number;
}

export interface PlayHistoryEntry {
  id: number;
  bvid: string;
  cid: number;
  title: string;
  owner_name: string;
  cover_hash: string | null;
  played_at: number;
}

export interface LyricsEntry {
  track_key: string;
  source: string;
  format: string;
  content: string;
  offset_ms: number;
  updated_at: number;
}

export interface LyricsCandidate {
  id: string;
  source: string;
  title: string;
  artist: string;
  duration_sec: number | null;
  synced_lyrics: string | null;
  plain_lyrics: string | null;
}

export interface SearchResultPage {
  items: Track[];
  page: number;
  page_size: number;
  total: number;
  has_more: boolean;
}

export interface AudioQualityInfo {
  codec_id: number;
  codec_label: string;
  sample_rate: number;
  bit_depth: number | null;
  bitrate_kbps: number;
  cdn_host: string;
  is_fallback: boolean;
}

export type AudioQualityPref =
  | "auto_max"
  | "lossless_only_fallback_hq"
  | "high_aac"
  | "data_saver";

export type PlayMode = "sequential" | "repeat_one" | "repeat_all" | "shuffle";

export type PlaybackState = "idle" | "buffering" | "playing" | "paused" | "error";

export interface PlayableTrack {
  bvid: string;
  aid: number;
  cid: number;
  title: string;
  part_title: string | null;
  owner_name: string;
  cover_url: string;
  cover_hash: string | null;
  duration_sec: number;
  clip_segments?: TrackClipSegment[];
}

export interface PlaybackSnapshot {
  state: PlaybackState;
  track_key: string | null;
  position_ms: number;
  duration_ms: number;
  buffered_ms: number;
  quality: AudioQualityInfo | null;
  volume: number;
  muted: boolean;
  current_track: PlayableTrack | null;
  error_message: string | null;
}

export interface QueueSnapshot {
  items: PlayableTrack[];
  current_index: number | null;
  mode: PlayMode;
}

export interface EqBand {
  freq_hz: number;
  gain_db: number;
  q: number;
}

export interface EqSettings {
  enabled: boolean;
  preamp_db: number;
  bands: EqBand[];
}

export interface AppSettings {
  quality_pref: AudioQualityPref;
  audio_cache_limit_bytes: number;
  cover_cache_limit_bytes: number;
  close_to_tray: boolean;
  crossfade_secs: number;
  loudness_norm: boolean;
  volume: number;
  eq: EqSettings;
  perf_monitor_enabled: boolean;
  active_theme_id?: string;
}

export type ThemeAppearance = "dark" | "light";

export interface ThemeTokens {
  accent: string;
  accent_secondary: string;
  surface_window: string;
  surface_sidebar: string;
  surface_card: string;
  surface_card_hover: string;
  surface_dock: string;
  surface_modal: string;
  text_primary: string;
  text_secondary: string;
  text_muted: string;
  rim_inner: string;
  rim_subtle: string;
  glass_blur_px: number;
  border_radius_px: number;
}

export type ThemeWallpaperKind = "none" | "gradient" | "image";

export interface ThemeWallpaper {
  kind: ThemeWallpaperKind;
  value: string;
  opacity: number;
  blur_px: number;
}

export interface ThemeManifest {
  schema_version: number;
  id: string;
  name: string;
  author: string;
  version: string;
  description: string;
  appearance: ThemeAppearance;
  preview_colors: [string, string, string];
  tokens: ThemeTokens;
  wallpaper: ThemeWallpaper;
  custom_css?: string | null;
  source_url?: string | null;
  tags: string[];
  is_builtin: boolean;
}

export interface ThemePluginSource {
  id: string;
  name: string;
  url: string;
  enabled: boolean;
  is_official: boolean;
  updated_at: number;
}

export interface RemoteThemeCatalogItem {
  id: string;
  name: string;
  author: string;
  version: string;
  description: string;
  appearance: ThemeAppearance;
  preview_colors: [string, string, string];
  tags: string[];
  download_url: string;
  source_id: string;
  source_name: string;
  installed: boolean;
}

export interface ThemeCatalogResult {
  items: RemoteThemeCatalogItem[];
  warnings: string[];
}

export interface PerfMetrics {
  cpu_total_percent: number;
  cpu_core_percent: number;
  mem_total_bytes: number;
  mem_core_bytes: number;
  audio_cache_bytes: number;
  cover_cache_bytes: number;
  net_rx_bytes_per_sec: number;
  playback_state: PlaybackState;
  codec_label: string | null;
  sample_rate: number | null;
  underrun_count: number;
}

export interface CacheStats {
  audio_bytes: number;
  audio_entries: number;
  cover_bytes: number;
  cover_entries: number;
}

export type ResolvedBiliInput =
  | { kind: "bvid"; bvid: string; page: number | null }
  | { kind: "aid"; aid: number; page: number | null };

export type SyncEvent =
  | { kind: "folders_synced"; count: number }
  | { kind: "folder_tracks_synced"; media_id: number; count: number }
  | { kind: "account_updated"; is_logged_in: boolean; is_vip: boolean }
  | { kind: "quality_fallback"; track_key: string; codec_label: string }
  | { kind: "playback_changed"; snapshot: PlaybackSnapshot }
  | { kind: "queue_changed"; queue: QueueSnapshot }
  | { kind: "theme_changed"; theme: ThemeManifest }
  | { kind: "cookie_refresh_needed" }
  | { kind: "notice"; level: string; message: string };

export interface PingResponse {
  status: string;
  version: string;
  engine: string;
}

export function isTauriEnv(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export function sonoraCoverUrl(hash: string | null, size: 256 | 800 = 256): string | null {
  if (!hash) return null;
  const isWindows = navigator.userAgent.toLowerCase().includes("win");
  if (isWindows) {
    return `http://sonora-img.localhost/cover/${hash}?size=${size}`;
  }
  return `sonora-img://localhost/cover/${hash}?size=${size}`;
}

export async function ipcPing(): Promise<PingResponse> {
  if (!isTauriEnv()) {
    return { status: "browser-preview", version: "0.1.0", engine: "mock" };
  }
  return invoke<PingResponse>("ping");
}

// ---- Auth ----
export const ipcAuthGetAccount = () =>
  isTauriEnv() ? invoke<AccountInfo | null>("auth_get_account") : Promise.resolve(null);
export const ipcAuthQrGenerate = () => invoke<QrSession>("auth_qr_generate");
export const ipcAuthQrPoll = (qrcodeKey: string) =>
  invoke<QrPollStatus>("auth_qr_poll", { qrcodeKey });
export const ipcAuthLogout = () =>
  isTauriEnv() ? invoke<void>("auth_logout") : Promise.resolve();

// ---- Favorite folders ----
export const ipcFavListFolders = () =>
  isTauriEnv() ? invoke<FavFolder[]>("fav_list_folders") : Promise.resolve([]);
export const ipcFavFetchRemoteFolders = () =>
  invoke<FavFolder[]>("fav_fetch_remote_folders");
export const ipcFavPreviewRemoteFolder = (mediaId: number) =>
  invoke<FolderTrackItem[]>("fav_preview_remote_folder", { mediaId });
export const ipcFavPreviewRemoteFolderPage = (
  mediaId: number,
  kind: FavFolder["kind"],
  page: number,
) =>
  invoke<FolderPreviewPage>("fav_preview_remote_folder_page", { mediaId, kind, page });
export const ipcFavSyncNow = () => invoke<FavFolder[]>("fav_sync_now");
export const ipcFavGetFolderTracks = (mediaId: number, syncRemote: boolean) =>
  isTauriEnv()
    ? invoke<FolderTrackItem[]>("fav_get_folder_tracks", { mediaId, syncRemote })
    : Promise.resolve([]);
export const ipcFavCreateFolder = (title: string, intro: string, isPrivate: boolean) =>
  invoke<FavFolder>("fav_create_folder", { title, intro, isPrivate });
export const ipcFavEditFolder = (mediaId: number, title: string, intro: string, isPrivate: boolean) =>
  invoke<void>("fav_edit_folder", { mediaId, title, intro, isPrivate });
export const ipcFavDeleteFolder = (mediaId: number) =>
  invoke<void>("fav_delete_folder", { mediaId });
export const ipcFavDealTrack = (aid: number, addMediaIds: number[], delMediaIds: number[]) =>
  invoke<void>("fav_deal_track", { aid, addMediaIds, delMediaIds });

// ---- Local playlists ----
export const ipcPlaylistList = () =>
  isTauriEnv() ? invoke<LocalPlaylist[]>("playlist_list") : Promise.resolve([]);
export const ipcPlaylistCreate = (title: string, description: string) =>
  invoke<LocalPlaylist>("playlist_create", { title, description });
export const ipcPlaylistGetItems = (playlistId: string) =>
  invoke<LocalPlaylistTrackView[]>("playlist_get_items", { playlistId });
export const ipcPlaylistAddItems = (
  playlistId: string,
  items: Array<{ bvid: string; cid: number; custom_title: string | null }>,
) =>
  invoke<void>("playlist_add_items", {
    playlistId,
    items: items.map((i, idx) => ({
      playlist_id: playlistId,
      bvid: i.bvid,
      cid: i.cid,
      custom_title: i.custom_title,
      position: idx,
      added_at: 0,
    })),
  });
export const ipcPlaylistReorder = (playlistId: string, orderedPositions: number[]) =>
  invoke<void>("playlist_reorder", { playlistId, orderedPositions });
export const ipcPlaylistDelete = (id: string) => invoke<void>("playlist_delete", { id });
export const ipcPlaylistRename = (id: string, title: string) =>
  invoke<void>("playlist_rename", { id, title });
export const ipcPlaylistRemoveItem = (playlistId: string, position: number) =>
  invoke<void>("playlist_remove_item", { playlistId, position });
export const ipcPlaylistImportItems = (
  playlistId: string | null,
  newTitle: string | null,
  items: ImportPlaylistItem[],
  alsoAddToDefault = true,
) =>
  invoke<LocalPlaylist>("playlist_import_items", {
    playlistId,
    newTitle,
    items,
    alsoAddToDefault,
  });

// ---- Player ----
export const ipcPlayerPlayTrack = (track: PlayableTrack, startMs = 0) =>
  invoke<void>("player_play_track", { track, startMs });
export const ipcPlayerPlayQueue = (tracks: PlayableTrack[], startIndex: number) =>
  invoke<void>("player_play_queue", { tracks, startIndex });
export const ipcPlayerJumpQueue = (index: number) => invoke<void>("player_jump_queue", { index });
export const ipcPlayerTogglePause = () => invoke<void>("player_toggle_pause");
export const ipcPlayerResume = () => invoke<void>("player_resume");
export const ipcPlayerNext = () => invoke<void>("player_next");
export const ipcPlayerPrev = () => invoke<void>("player_prev");
export const ipcPlayerSeek = (positionMs: number) =>
  invoke<void>("player_seek", { positionMs: Math.max(0, Math.round(positionMs)) });
export const ipcPlayerSetVolume = (volume: number) => invoke<void>("player_set_volume", { volume });
export const ipcPlayerSetMute = (muted: boolean) => invoke<void>("player_set_mute", { muted });
export const ipcPlayerSetMode = (mode: PlayMode) => invoke<void>("player_set_mode", { mode });
export const ipcPlayerSetQualityPref = (pref: AudioQualityPref) =>
  invoke<void>("player_set_quality_pref", { pref });
export const ipcPlayerSetEq = (eq: EqSettings) => invoke<void>("player_set_eq", { eq });
export const ipcPlayerSetLoudnessNorm = (enabled: boolean) =>
  invoke<void>("player_set_loudness_norm", { enabled });
export const ipcPlayerSetCrossfade = (secs: number) =>
  invoke<void>("player_set_crossfade", { secs });
export const ipcPlayerSetClipBypass = (bypass: boolean) =>
  invoke<void>("player_set_clip_bypass", { bypass });

// ---- Track clips ----
export const ipcTrackClipGet = (bvid: string, cid: number) =>
  invoke<TrackClip | null>("track_clip_get", { bvid, cid });
export const ipcTrackClipSave = (
  bvid: string,
  cid: number,
  segments: TrackClipSegment[],
) => invoke<TrackClip>("track_clip_save", { bvid, cid, segments });
export const ipcTrackClipDelete = (bvid: string, cid: number) =>
  invoke<void>("track_clip_delete", { bvid, cid });
export const ipcTrackClipListBvids = () =>
  isTauriEnv() ? invoke<string[]>("track_clip_list_bvids") : Promise.resolve([]);
export const ipcPlayerGetSnapshot = () =>
  isTauriEnv() ? invoke<PlaybackSnapshot>("player_get_snapshot") : Promise.resolve(null);
export const ipcPlayerGetQueue = () =>
  isTauriEnv() ? invoke<QueueSnapshot>("player_get_queue") : Promise.resolve(null);
export const ipcProbeQuality = (bvid: string, cid: number, pref: AudioQualityPref = "auto_max") =>
  invoke<AudioQualityInfo>("player_probe_quality", { bvid, cid, pref });
export const ipcPlayHistoryList = (limit = 50) =>
  isTauriEnv() ? invoke<PlayHistoryEntry[]>("play_history_list", { limit }) : Promise.resolve([]);

// ---- Search & video ----
export const ipcSearchBili = (keyword: string, page = 1) =>
  invoke<SearchResultPage>("search_bili", { keyword, page });
export const ipcResolveBiliInput = (input: string) =>
  invoke<ResolvedBiliInput>("resolve_bili_input", { input });
export const ipcVideoGetParts = (bvid: string) =>
  invoke<{ track: Track; parts: TrackPart[] }>("video_get_parts", { bvid });

// ---- Lyrics ----
export const ipcLyricsGet = (
  bvid: string,
  cid: number,
  title: string,
  ownerName: string,
  forceRefresh = false,
) =>
  invoke<LyricsEntry>("lyrics_get", { bvid, cid, title, ownerName, forceRefresh });
export const ipcLyricsSearchCandidates = (query: string, artist?: string) =>
  invoke<LyricsCandidate[]>("lyrics_search_candidates", { query, artist: artist ?? null });
export const ipcLyricsSelectCandidate = (trackKey: string, candidate: LyricsCandidate) =>
  invoke<LyricsEntry>("lyrics_select_candidate", { trackKey, candidate });
export const ipcLyricsSetOffset = (trackKey: string, offsetMs: number) =>
  invoke<void>("lyrics_set_offset", { trackKey, offsetMs });
export const ipcLyricsImportLrc = (trackKey: string, content: string) =>
  invoke<LyricsEntry>("lyrics_import_lrc", { trackKey, content });

// ---- Settings / Cache / Visibility ----
export const ipcSettingsGetAll = () => invoke<AppSettings>("settings_get_all");
export const ipcSettingsUpdate = (settings: AppSettings) =>
  invoke<void>("settings_update", { settings });
export const ipcCacheGetStats = () => invoke<CacheStats>("cache_get_stats");
export const ipcCacheClear = (covers: boolean, audio: boolean) =>
  invoke<CacheStats>("cache_clear", { covers, audio });
export const ipcUiSetVisibility = (visible: boolean) =>
  isTauriEnv() ? invoke<void>("ui_set_visibility", { visible }) : Promise.resolve();

// ---- Window helpers & Performance Monitor ----
export const ipcWindowShowMain = () => invoke<void>("window_show_main");
export const ipcWindowHideTrayMenu = () => invoke<void>("window_hide_tray_menu");
export const ipcAppQuit = () => invoke<void>("app_quit");
export const ipcPerfGetMetrics = () => invoke<PerfMetrics>("perf_get_metrics");
export const ipcPerfMonitorSetOpen = (open: boolean) =>
  invoke<void>("perf_monitor_set_open", { open });

// ---- Themes & Community Theme Plugins ----
export const ipcThemeListInstalled = () =>
  isTauriEnv() ? invoke<ThemeManifest[]>("theme_list_installed") : Promise.resolve([]);
export const ipcThemeGetActive = () =>
  isTauriEnv() ? invoke<ThemeManifest>("theme_get_active") : Promise.resolve(null);
export const ipcThemeApply = (id: string) =>
  invoke<ThemeManifest>("theme_apply", { id });
export const ipcThemeSaveCustom = (manifest: ThemeManifest, applyImmediately = true) =>
  invoke<ThemeManifest>("theme_save_custom", { manifest, applyImmediately });
export const ipcThemeDelete = (id: string) =>
  invoke<ThemeManifest>("theme_delete", { id });
export const ipcThemeExportJson = (id: string) =>
  invoke<string>("theme_export_json", { id });
export const ipcThemeImportJson = (json: string, applyImmediately = true) =>
  invoke<ThemeManifest>("theme_import_json", { json, applyImmediately });
export const ipcThemeOpenFolder = () => invoke<string>("theme_open_folder");
export const ipcThemeSourcesList = () =>
  isTauriEnv() ? invoke<ThemePluginSource[]>("theme_sources_list") : Promise.resolve([]);
export const ipcThemeSourceAdd = (name: string, url: string) =>
  invoke<ThemePluginSource>("theme_source_add", { name, url });
export const ipcThemeSourceToggle = (id: string, enabled: boolean) =>
  invoke<void>("theme_source_toggle", { id, enabled });
export const ipcThemeSourceRemove = (id: string) =>
  invoke<void>("theme_source_remove", { id });
export const ipcThemeCatalogFetch = () =>
  isTauriEnv()
    ? invoke<ThemeCatalogResult>("theme_catalog_fetch")
    : Promise.resolve({ items: [], warnings: [] });
export const ipcThemeInstallFromUrl = (url: string, applyImmediately = true) =>
  invoke<ThemeManifest>("theme_install_from_url", { url, applyImmediately });

function toDataView(raw: unknown): DataView | null {
  if (raw instanceof ArrayBuffer) {
    return new DataView(raw);
  }
  if (ArrayBuffer.isView(raw)) {
    return new DataView(raw.buffer, raw.byteOffset, raw.byteLength);
  }
  if (Array.isArray(raw)) {
    const bytes = new Uint8Array(raw);
    return new DataView(bytes.buffer);
  }
  return null;
}

/**
 * Starts the 20Hz binary tick channel piping frames straight into `liveBus` (zero React re-renders).
 */
export async function startPlaybackTickStream(): Promise<() => void> {
  if (!isTauriEnv()) return () => {};
  const channel = new Channel<ArrayBuffer>();
  channel.onmessage = (raw) => {
    const view = toDataView(raw);
    if (!view || view.byteLength < 17) return;
    const pos = Number(view.getBigUint64(0, true));
    const buf = Number(view.getBigUint64(8, true));
    const state = view.getUint8(16);
    publishTick(pos, buf, state);
  };
  await invoke("subscribe_playback_tick", { channel });
  return () => {
    channel.onmessage = () => {};
  };
}

/**
 * Starts the 60Hz binary 128-byte FFT spectrum channel piping frames straight into `liveBus`.
 */
export async function startSpectrumStream(): Promise<() => void> {
  if (!isTauriEnv()) return () => {};
  const reusableBands = new Float32Array(32);
  const channel = new Channel<ArrayBuffer>();
  channel.onmessage = (raw) => {
    const view = toDataView(raw);
    if (!view || view.byteLength < 128) return;
    for (let i = 0; i < 32; i++) {
      reusableBands[i] = view.getFloat32(i * 4, true);
    }
    publishSpectrum(reusableBands);
  };
  await invoke("subscribe_spectrum", { channel });
  return () => {
    channel.onmessage = () => {};
  };
}

export async function startSyncEventStream(onEvent: (event: SyncEvent) => void): Promise<() => void> {
  if (!isTauriEnv()) return () => {};
  const channel = new Channel<SyncEvent>();
  channel.onmessage = onEvent;
  await invoke("subscribe_sync_events", { channel });
  return () => {
    channel.onmessage = () => {};
  };
}
