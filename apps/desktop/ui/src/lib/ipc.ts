import { awaitingPlayback, ordered, selectPlayback, seekPlayback } from "./transport";
import { Channel, invoke } from "@tauri-apps/api/core";
import { publishSpectrum, publishTick } from "./liveBus";

export type BackupSection = "library" | "lyrics" | "clips" | "themes" | "settings";
export type ImportPolicy = "merge" | "skip" | "replace";
export interface BackupPreview {
  app_version: string;
  created_at: number;
  token: string;
  sections: Array<{
    section: BackupSection;
    total: number;
    conflicts: number;
    examples: string[];
    details: string;
  }>;
}

export const ipcBackupExport = (sections: BackupSection[]) =>
  invoke<string>("backup_export", { sections });
export const ipcBackupPreview = (text: string) =>
  invoke<BackupPreview>("backup_preview", { text });
export const ipcBackupImport = (text: string, token: string, sections: BackupSection[], policy: ImportPolicy) =>
  invoke<{ written: number; backup_path: string | null }>("backup_import", {
    text, token, sections, policy,
  });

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

export type AuthLifecycleState =
  | "logged_out"
  | "local_profile"
  | "verified"
  | "offline"
  | "expired";

export interface AuthSessionSnapshot {
  state: AuthLifecycleState;
  account: AccountInfo | null;
  has_credentials: boolean;
  needs_cookie_refresh: boolean;
  cookie_refresh_timestamp: number | null;
  last_verified_at: number | null;
  status_message: string | null;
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
  | { status: "cancelled" }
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
  account_mid?: number;
  kind: "created" | "collected" | "season";
  title: string;
  intro: string;
  cover_url: string | null;
  cover_hash: string | null;
  media_count: number;
  is_private: boolean;
  is_default?: boolean;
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

export interface LocalPlaylistItem {
  item_id?: string;
  playlist_id: string;
  bvid: string;
  cid: number;
  segment_id?: string | null;
  custom_title: string | null;
  custom_artist?: string | null;
  custom_album?: string | null;
  custom_cover_hash?: string | null;
  tags?: string[];
  position: number;
  added_at: number;
}

export interface LocalPlaylistTrackView {
  item_id?: string;
  position: number;
  segment_id?: string | null;
  custom_title: string | null;
  custom_artist?: string | null;
  custom_album?: string | null;
  custom_cover_hash?: string | null;
  tags?: string[];
  added_at: number;
  cid: number;
  track: Track;
}

export interface ImportPlaylistItem {
  item_id?: string | null;
  track: Track;
  cid: number;
  segment_id?: string | null;
  custom_title: string | null;
  custom_artist?: string | null;
  custom_album?: string | null;
  custom_cover_hash?: string | null;
  tags?: string[];
}

export type LocalLibrarySortBy =
  | "added_at_desc"
  | "added_at_asc"
  | "play_count_desc"
  | "play_count_asc"
  | "owner_name_asc"
  | "owner_name_desc";

export interface LocalLibrarySearchQuery {
  query?: string;
  playlist_id?: string | null;
  artist?: string | null;
  owner_name?: string | null;
  part?: string | null;
  tag?: string | null;
  album?: string | null;
  sort_by?: LocalLibrarySortBy;
  page?: number;
  page_size?: number;
}

export interface LocalLibrarySearchHit {
  item_id: string;
  playlist_id: string;
  playlist_title: string;
  position: number;
  cid: number;
  segment_id: string | null;
  custom_title: string | null;
  custom_artist: string | null;
  custom_album: string | null;
  custom_cover_hash?: string | null;
  tags: string[];
  part_title: string | null;
  part_num: number | null;
  added_at: number;
  play_count: number;
  track: Track;
}

export interface LocalLibrarySearchResult {
  items: LocalLibrarySearchHit[];
  total: number;
  page: number;
  page_size: number;
  has_more: boolean;
  elapsed_ms: number;
}

export interface PlaylistItemMetadataPatch {
  custom_title: string | null;
  custom_artist: string | null;
  custom_album: string | null;
  custom_cover_hash: string | null;
  tags: string[];
}

export interface CustomCoverUploadResult {
  cover_hash: string;
  palette: ColorPalette | null;
}

export interface TagSummary {
  tag: string;
  count: number;
}

export interface DuplicateGroup {
  group_key: string;
  playlist_id: string;
  playlist_title: string;
  bvid: string;
  cid: number;
  segment_id: string | null;
  clip_signature: string;
  recommended_keep_item_id: string;
  items: LocalPlaylistTrackView[];
}

export interface DuplicateMergeResult {
  playlist_id: string;
  kept_item: LocalPlaylistItem;
  previous_kept_item: LocalPlaylistItem;
  removed_items: LocalPlaylistItem[];
}

export type SmartPlaylistMatchMode = "all" | "any";

export type SmartRuleField =
  | "title"
  | "artist"
  | "album"
  | "owner_name"
  | "tag"
  | "playlist_id"
  | "duration_sec"
  | "play_count"
  | "added_within_days"
  | "has_clip"
  | "is_favorited"
  | "is_multi_part";

export type SmartRuleOp =
  | "contains"
  | "not_contains"
  | "equals"
  | "not_equals"
  | "gt"
  | "gte"
  | "lt"
  | "lte"
  | "is_true"
  | "is_false";

export interface SmartPlaylistRule {
  field: SmartRuleField;
  op: SmartRuleOp;
  value: string;
}

export interface SmartPlaylistRuleSet {
  match_mode: SmartPlaylistMatchMode;
  rules: SmartPlaylistRule[];
}

export interface SmartPlaylist {
  id: string;
  title: string;
  description: string;
  rule_set: SmartPlaylistRuleSet;
  sort_by: LocalLibrarySortBy;
  limit_count: number | null;
  matched_count: number;
  created_at: number;
  updated_at: number;
}

export interface FolderPreviewPage {
  items: FolderTrackItem[];
  page: number;
  has_more: boolean;
}

export interface FavoriteStateSnapshot {
  local_bvids: string[];
  remote_default_folder: FavFolder | null;
  remote_bvids: string[];
  sync_remote_on_heart: boolean;
  account_mid: number | null;
}

export interface HeartToggleResult {
  bvid: string;
  local_favorited: boolean;
  remote_attempted: boolean;
  remote_favorited: boolean | null;
  remote_error: string | null;
  remote_folder_title: string | null;
}

export type FavSyncCheckpointStatus = "in_progress" | "paused" | "failed" | "completed";

export interface FavSyncCheckpoint {
  account_mid: number;
  media_id: number;
  kind: FavFolder["kind"];
  target_playlist_id: string | null;
  last_completed_page: number;
  has_more: boolean;
  staged_count: number;
  status: FavSyncCheckpointStatus;
  last_error: string | null;
  updated_at: number;
}

export interface SyncMetadataConflict {
  item_id: string | null;
  bvid: string;
  local_title: string;
  remote_title: string;
  local_custom_title: string | null;
  local_custom_artist: string | null;
  local_custom_album: string | null;
  local_tags: string[];
  remote_is_invalid: boolean;
  local_is_invalid: boolean;
}

export interface SyncRemovedCandidate {
  item_id: string | null;
  bvid: string;
  cid: number;
  title: string;
  owner_name: string;
  has_local_custom_fields: boolean;
  has_clips: boolean;
  has_lyrics: boolean;
}

export interface FavSyncPreview {
  account_mid: number;
  media_id: number;
  kind: FavFolder["kind"];
  folder_title: string;
  target_playlist_id: string | null;
  complete: boolean;
  loaded_pages: number;
  total_staged: number;
  has_more: boolean;
  last_error: string | null;
  to_add: FolderTrackItem[];
  remote_removed: SyncRemovedCandidate[];
  metadata_conflicts: SyncMetadataConflict[];
  invalid_remote: FolderTrackItem[];
}

export interface FavSyncApplyOptions {
  media_id: number;
  target_playlist_id: string | null;
  add_new: boolean;
  remove_missing_from_playlist: boolean;
  preserve_local_custom_fields: boolean;
  skip_invalid_new?: boolean;
}

export interface FavSyncApplyResult {
  media_id: number;
  added_count: number;
  removed_count: number;
  updated_count: number;
  preserved_custom_count: number;
  deletion_skipped_incomplete: boolean;
}

export interface PlaylistSyncLinkInfo {
  account_mid: number;
  media_id: number;
  kind: FavFolder["kind"];
  folder_title: string;
  last_synced_at: number;
}

export interface InvalidTrackEntry {
  bvid: string;
  cid: number;
  title: string;
  owner_name: string;
  duration_sec: number;
  playlist_ids: string[];
  item_ids: string[];
  has_clips: boolean;
  has_lyrics: boolean;
  reason: string;
}

export interface InvalidScanReport {
  scanned_count: number;
  invalid_items: InvalidTrackEntry[];
  check_failed_bvids: string[];
}

export interface TrackReplacementPreview {
  old_bvid: string;
  old_cid: number;
  old_title: string;
  old_duration_sec: number;
  new_track: Track;
  new_parts: TrackPart[];
  selected_part: TrackPart | null;
  page_out_of_range: boolean;
  page_warning: string | null;
  duration_diff_sec: number;
  affected_playlist_items: number;
  existing_clip_segments: TrackClipSegment[];
  migrated_clip_segments: TrackClipSegment[];
  clip_clamped_warning: boolean;
  has_default_clip: boolean;
  has_lyrics_cache: boolean;
  has_lyrics_user_draft: boolean;
  lyrics_revisions_count: number;
}

export interface TrackReplacementResult {
  old_bvid: string;
  old_cid: number;
  new_bvid: string;
  new_cid: number;
  updated_items_count: number;
  migrated_clips_count: number;
  migrated_lyrics_entries: number;
  migrated_lyrics_drafts: number;
  migrated_lyrics_revisions: number;
  clip_clamped: boolean;
}

export type ClipScope = "part" | "default" | "all_video";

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

export interface LyricsRevision {
  id: number;
  track_key: string;
  source: string;
  format: string;
  content: string;
  offset_ms: number;
  note: string;
  created_at: number;
}

export interface LyricsCandidate {
  confidence?: number;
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

export type PlaybackErrorKind =
  | "network_offline"
  | "auth_expired"
  | "quality_unavailable"
  | "decode_corrupted"
  | "device_unavailable"
  | "cancelled"
  | "unknown";

export type LoudnessMode = "track" | "album";

export interface AudioDeviceInfo {
  id: string;
  name: string;
  is_default: boolean;
  sample_rate: number | null;
  channels: number | null;
}

export interface AudioDeviceStatus {
  selected_device: string | null;
  active_device_name: string | null;
  sample_rate: number | null;
  channels: number | null;
  available: boolean;
  error_message: string | null;
}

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
  request_id?: number;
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
  error_kind?: PlaybackErrorKind | null;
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
  loudness_target_lufs?: number;
  loudness_mode?: LoudnessMode;
  volume: number;
  eq: EqSettings;
  perf_monitor_enabled: boolean;
  active_theme_id?: string;
  skip_on_error?: boolean;
  output_device_name?: string | null;
  sync_remote_favorite_on_heart?: boolean;
  lyric_sources?: string[];
  lyric_locks?: Record<string,string>;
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
  underrun_ms: number;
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

export interface ResolvedBiliVideo {
  input: ResolvedBiliInput;
  track: Track;
  parts: TrackPart[];
  requested_page: number | null;
  selected_part: TrackPart | null;
  page_out_of_range: boolean;
  warning: string | null;
}

/**
 * Shared client-side detector for BV / AV IDs, full Bilibili URLs, `b23.tv` short links,
 * and share text containing any of them (keeps Main Search, Ctrl+K, and Import consistent).
 */
export function isBiliLinkOrId(input: string): boolean {
  const trimmed = input.trim();
  if (!trimmed) return false;
  return (
    /\bBV[0-9A-Za-z]{10}\b/i.test(trimmed) ||
    /\bav\d+\b/i.test(trimmed) ||
    /(?:https?:\/\/)?(?:(?:www|m)\.)?bilibili\.com\/[^\s]+/i.test(trimmed) ||
    /(?:https?:\/\/)?(?:www\.)?b23\.tv\/[0-9A-Za-z._~:/?#[\]@!$&'()*+,;=%-]+/i.test(trimmed)
  );
}

/**
 * Splits batch-pasted links/IDs/share text into individual resolvable items without
 * corrupting share text titles that contain spaces alongside a URL.
 */
export function extractBiliTokens(raw: string): string[] {
  const results: string[] = [];
  const lines = raw
    .split(/[\r\n,;，；]+/)
    .map((line) => line.trim())
    .filter(Boolean);

  const tokenRe =
    /(?:https?:\/\/)?(?:(?:www|m)\.)?(?:bilibili\.com|b23\.tv)\/[^\s\u3000)]+|\bBV[0-9A-Za-z]{10}(?:[?&]p=-?\d+|\s+p=?\d+)?|\bav\d+(?:[?&]p=-?\d+|\s+p=?\d+)?/gi;

  for (const line of lines) {
    const matches = line.match(tokenRe);
    if (matches && matches.length > 0) {
      for (const m of matches) {
        const cleaned = m.replace(/[)\]》】.。]+$/, "").trim();
        if (cleaned) results.push(cleaned);
      }
    } else if (line) {
      results.push(line);
    }
  }
  return results;
}

export function isCancelledError(err: unknown): boolean {
  if (typeof err === "object" && err !== null && "kind" in err) {
    return (err as { kind?: unknown }).kind === "cancelled";
  }
  return false;
}

export type UpdateCheckStatus =
  | "idle"
  | "checking"
  | "current"
  | "available"
  | "unavailable"
  | "error";

export type UpdateErrorKind =
  | "offline"
  | "timeout"
  | "rate_limited"
  | "no_release"
  | "server_error"
  | "invalid_payload"
  | "payload_too_large"
  | "storage_corrupted"
  | "network";

export interface UpdateStatusSnapshot {
  enabled: boolean;
  current_version: string;
  status: UpdateCheckStatus;
  latest_version: string | null;
  notes: string | null;
  last_success_at: number | null;
  last_attempt_at: number | null;
  error_kind: UpdateErrorKind | null;
  error_message: string | null;
  should_prompt: boolean;
  preferences_corrupted: boolean;
  release_page_url: string;
}

export type SyncEvent =
  | { kind: "lyrics_changed"; track_key: string }
  | { kind: "floating_changed"; kind_name: "mini" | "lyrics"; open: boolean }
  | { kind: "toggle_desktop_lyrics" }
  | { kind: "folders_synced"; count: number }
  | { kind: "folder_tracks_synced"; media_id: number; count: number }
  | { kind: "account_updated"; is_logged_in: boolean; is_vip: boolean }
  | { kind: "account_session_changed"; session: AuthSessionSnapshot }
  | { kind: "favorite_state_changed" }
  | { kind: "quality_fallback"; track_key: string; codec_label: string }
  | { kind: "playback_changed"; snapshot: PlaybackSnapshot }
  | { kind: "queue_changed"; queue: QueueSnapshot }
  | { kind: "device_status_changed"; status: AudioDeviceStatus }
  | { kind: "palette_changed"; bvid:string; cid:number; palette:ColorPalette|null }
  | { kind: "theme_changed"; theme: ThemeManifest }
  | { kind: "update_changed"; status: UpdateStatusSnapshot }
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
    return { status: "browser-preview", version: "0.2.0", engine: "mock" };
  }
  return invoke<PingResponse>("ping");
}

// ---- Auth (L05) ----
export const ipcAuthGetAccount = () =>
  isTauriEnv() ? invoke<AccountInfo | null>("auth_get_account") : Promise.resolve(null);
export const ipcAuthGetSession = (): Promise<AuthSessionSnapshot> =>
  isTauriEnv()
    ? invoke<AuthSessionSnapshot>("auth_get_session")
    : Promise.resolve({
        state: "logged_out",
        account: null,
        has_credentials: false,
        needs_cookie_refresh: false,
        cookie_refresh_timestamp: null,
        last_verified_at: null,
        status_message: null,
      });
export const ipcAuthVerifySession = (): Promise<AuthSessionSnapshot> =>
  isTauriEnv() ? invoke<AuthSessionSnapshot>("auth_verify_session") : ipcAuthGetSession();
export const ipcAuthQrGenerate = () => invoke<QrSession>("auth_qr_generate");
export const ipcAuthQrPoll = (qrcodeKey: string) =>
  invoke<QrPollStatus>("auth_qr_poll", { qrcodeKey });
export const ipcAuthQrCancel = () =>
  isTauriEnv() ? invoke<void>("auth_qr_cancel") : Promise.resolve();
export const ipcAuthLogout = () =>
  isTauriEnv() ? invoke<void>("auth_logout") : Promise.resolve();

// ---- Favorite folders, local/remote hearts & incremental sync (L04) ----
export const ipcFavGetFavoriteState = (): Promise<FavoriteStateSnapshot> =>
  isTauriEnv()
    ? invoke<FavoriteStateSnapshot>("fav_get_favorite_state")
    : Promise.resolve({
        local_bvids: [],
        remote_default_folder: null,
        remote_bvids: [],
        sync_remote_on_heart: false,
        account_mid: null,
      });
export const ipcFavSetSyncRemoteOnHeart = (enabled: boolean) =>
  invoke<void>("fav_set_sync_remote_on_heart", { enabled });
export const ipcFavToggleHeart = (
  bvid: string,
  cid = 0,
  aid = 0,
  syncRemote?: boolean,
) =>
  invoke<HeartToggleResult>("fav_toggle_heart", {
    bvid,
    cid,
    aid,
    syncRemote: syncRemote ?? null,
  });
export const ipcFavToggleRemoteDefault = (
  bvid: string,
  aid = 0,
  desired?: boolean,
) =>
  invoke<HeartToggleResult>("fav_toggle_remote_default", {
    bvid,
    aid,
    desired: desired ?? null,
  });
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
export const ipcFavSyncFolderIncremental = (
  mediaId: number,
  kind: FavFolder["kind"],
  folderTitle: string,
  targetPlaylistId: string | null = null,
  reset = false,
  maxPages?: number,
) =>
  invoke<FavSyncPreview>("fav_sync_folder_incremental", {
    mediaId,
    kind,
    folderTitle,
    targetPlaylistId,
    reset,
    maxPages: maxPages ?? null,
  });
export const ipcFavSyncGetCheckpoint = (mediaId: number) =>
  invoke<FavSyncCheckpoint | null>("fav_sync_get_checkpoint", { mediaId });
export const ipcFavSyncApplyPreview = (options: FavSyncApplyOptions) =>
  invoke<FavSyncApplyResult>("fav_sync_apply_preview", { options });
export const ipcFavSyncDiscardCheckpoint = (mediaId: number) =>
  invoke<void>("fav_sync_discard_checkpoint", { mediaId });
export const ipcPlaylistSetSyncLink = (
  playlistId: string,
  mediaId: number,
  kind: FavFolder["kind"],
  folderTitle: string,
) =>
  invoke<void>("playlist_set_sync_link", { playlistId, mediaId, kind, folderTitle });
export const ipcPlaylistGetSyncLink = (playlistId: string) =>
  isTauriEnv()
    ? invoke<PlaylistSyncLinkInfo | null>("playlist_get_sync_link", { playlistId })
    : Promise.resolve(null);
export const ipcLibraryScanInvalidTracks = (
  playlistId: string | null = null,
  checkRemote = true,
) =>
  invoke<InvalidScanReport>("library_scan_invalid_tracks", { playlistId, checkRemote });
export const ipcLibraryPreviewReplaceTrack = (
  oldBvid: string,
  oldCid: number,
  newInput: string,
  explicitNewCid?: number | null,
) =>
  invoke<TrackReplacementPreview>("library_preview_replace_track", {
    oldBvid,
    oldCid,
    newInput,
    explicitNewCid: explicitNewCid ?? null,
  });
export const ipcLibraryReplaceTrack = (
  oldBvid: string,
  oldCid: number,
  newInput: string,
  explicitNewCid?: number | null,
  migrateClips = true,
  migrateLyrics = true,
) =>
  invoke<TrackReplacementResult>("library_replace_track", {
    oldBvid,
    oldCid,
    newInput,
    explicitNewCid: explicitNewCid ?? null,
    migrateClips,
    migrateLyrics,
  });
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
export const ipcPlaylistRemoveItemsBatch = (playlistId: string, positions: number[]) =>
  invoke<LocalPlaylistItem[]>("playlist_remove_items_batch", { playlistId, positions });
export const ipcPlaylistRemoveItemsByIds = (playlistId: string, itemIds: string[]) =>
  invoke<LocalPlaylistItem[]>("playlist_remove_items_by_ids", { playlistId, itemIds });
export const ipcPlaylistRestoreItems = (playlistId: string, items: LocalPlaylistItem[]) =>
  invoke<void>("playlist_restore_items", { playlistId, items });
export const ipcPlaylistUpdateItemMetadata = (
  itemId: string,
  patch: PlaylistItemMetadataPatch,
) => invoke<LocalPlaylistItem>("playlist_update_item_metadata", { itemId, patch });
export const ipcLibraryUploadCustomCover = (bytes: number[]) =>
  invoke<CustomCoverUploadResult>("library_upload_custom_cover", { bytes });
export const ipcLibraryBatchUpdateTags = (
  itemIds: string[],
  addTags: string[],
  removeTags: string[],
) => invoke<number>("library_batch_update_tags", { itemIds, addTags, removeTags });
export const ipcLibraryListTags = (playlistId?: string | null) =>
  isTauriEnv()
    ? invoke<TagSummary[]>("library_list_tags", { playlistId: playlistId ?? null })
    : Promise.resolve([]);
export const ipcLibraryDetectDuplicates = (playlistId?: string | null) =>
  isTauriEnv()
    ? invoke<DuplicateGroup[]>("library_detect_duplicates", { playlistId: playlistId ?? null })
    : Promise.resolve([]);
export const ipcLibraryMergeDuplicates = (
  playlistId: string,
  keepItemId: string,
  removeItemIds: string[],
  mergeMetadata = true,
) =>
  invoke<DuplicateMergeResult>("library_merge_duplicates", {
    playlistId,
    keepItemId,
    removeItemIds,
    mergeMetadata,
  });

// ---- Smart playlists ----
export const ipcSmartPlaylistList = () =>
  isTauriEnv() ? invoke<SmartPlaylist[]>("smart_playlist_list") : Promise.resolve([]);
export const ipcSmartPlaylistCreate = (
  title: string,
  description: string,
  ruleSet: SmartPlaylistRuleSet,
  sortBy: LocalLibrarySortBy,
  limitCount: number | null,
) =>
  invoke<SmartPlaylist>("smart_playlist_create", {
    title,
    description,
    ruleSet,
    sortBy,
    limitCount,
  });
export const ipcSmartPlaylistUpdate = (
  id: string,
  title: string,
  description: string,
  ruleSet: SmartPlaylistRuleSet,
  sortBy: LocalLibrarySortBy,
  limitCount: number | null,
) =>
  invoke<SmartPlaylist>("smart_playlist_update", {
    id,
    title,
    description,
    ruleSet,
    sortBy,
    limitCount,
  });
export const ipcSmartPlaylistDelete = (id: string) =>
  invoke<void>("smart_playlist_delete", { id });
export const ipcSmartPlaylistGetItems = (id: string) =>
  invoke<LocalPlaylistTrackView[]>("smart_playlist_get_items", { id });
export const ipcSmartPlaylistPreview = (
  ruleSet: SmartPlaylistRuleSet,
  sortBy: LocalLibrarySortBy,
  limitCount: number | null,
) =>
  invoke<LocalPlaylistTrackView[]>("smart_playlist_preview", {
    ruleSet,
    sortBy,
    limitCount,
  });
export const ipcLibrarySearchLocal = (query: LocalLibrarySearchQuery) =>
  isTauriEnv()
    ? invoke<LocalLibrarySearchResult>("library_search_local", { query })
    : Promise.resolve({
        items: [],
        total: 0,
        page: query.page ?? 1,
        page_size: query.page_size ?? 24,
        has_more: false,
        elapsed_ms: 0,
      });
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
  selectPlayback({ command: "player_play_track", args: { track, startMs }, track, position: startMs });
export const ipcPlayerPlayQueue = (tracks: PlayableTrack[], startIndex: number) =>
  selectPlayback({ command: "player_play_queue", args: { tracks, startIndex }, track: tracks[startIndex] });
export const ipcPlayerJumpQueue = (index: number, track: PlayableTrack) =>
  selectPlayback({ command: "player_jump_queue", args: { index, expected: [track.bvid, track.cid] }, track });
export const ipcPlayerReorderQueue = (fromIndex: number, toIndex: number) =>
  ordered("player_reorder_queue", { fromIndex, toIndex });
export const ipcPlayerRemoveQueueItem = (index: number) =>
  ordered("player_remove_queue_item", { index });
export const ipcPlayerPlayNext = (track: PlayableTrack) =>
  ordered("player_play_next", { track });
export const ipcPlayerClearQueue = () => ordered("player_clear_queue");
export const ipcPlayerTogglePause = () => ordered("player_toggle_pause");
export const ipcPlayerResume = () => ordered("player_resume");
export const ipcPlayerNext = () => ordered("player_next");
export const ipcPlayerPrev = () => ordered("player_prev");
export const ipcPlayerRetry = () => ordered("player_retry");
export const ipcPlayerSetSkipOnError = (enabled: boolean) =>
  invoke<void>("player_set_skip_on_error", { enabled });
export const ipcPracticeLoop = (track: PlayableTrack, bounds: [number, number] | null) =>
  invoke<void>("player_practice_loop", { bvid: track.bvid, cid: track.cid, bounds });
export const ipcSleepTimer = (minutes: number | null) => invoke<void>("player_sleep_timer", { minutes });
export const ipcPlayerSeek = seekPlayback;
export const ipcPlayerSetVolume = (volume: number) => invoke<void>("player_set_volume", { volume });
export const ipcPlayerSetMute = (muted: boolean) => invoke<void>("player_set_mute", { muted });
export const ipcPlayerSetMode = (mode: PlayMode) => ordered("player_set_mode", { mode });
export const ipcPlayerSetQualityPref = (pref: AudioQualityPref) =>
  invoke<void>("player_set_quality_pref", { pref });
export const ipcPlayerSetEq = (eq: EqSettings) => invoke<void>("player_set_eq", { eq });
export const ipcPlayerSetLoudnessNorm = (enabled: boolean) =>
  invoke<void>("player_set_loudness_norm", { enabled });
export const ipcPlayerSetLoudnessConfig = (
  enabled: boolean,
  targetLufs: number,
  mode: LoudnessMode,
) => invoke<void>("player_set_loudness_config", { enabled, targetLufs, mode });
export const ipcPlayerListOutputDevices = (): Promise<AudioDeviceInfo[]> =>
  isTauriEnv() ? invoke<AudioDeviceInfo[]>("player_list_output_devices") : Promise.resolve([]);
export const ipcPlayerGetDeviceStatus = (): Promise<AudioDeviceStatus | null> =>
  isTauriEnv() ? invoke<AudioDeviceStatus>("player_get_device_status") : Promise.resolve(null);
export const ipcPlayerSetOutputDevice = (deviceName: string | null) =>
  invoke<AudioDeviceStatus>("player_set_output_device", { deviceName });
export const ipcPlayerSetCrossfade = (secs: number) =>
  invoke<void>("player_set_crossfade", { secs });
export const ipcPlayerSetClipBypass = (
  bypass: boolean,
  bvid?: string | null,
  cid?: number | null,
) =>
  invoke<void>("player_set_clip_bypass", {
    bypass,
    bvid: bvid ?? null,
    cid: cid ?? null,
  });

// ---- Track clips ----
export const ipcTrackClipGet = (bvid: string, cid: number, exactOnly = false) =>
  invoke<TrackClip | null>("track_clip_get", { bvid, cid, exactOnly });
export const ipcTrackClipSave = (
  bvid: string,
  cid: number,
  segments: TrackClipSegment[],
  maxDurationMs?: number | null,
) =>
  invoke<TrackClip>("track_clip_save", {
    bvid,
    cid,
    segments,
    maxDurationMs: maxDurationMs ?? null,
  });
export const ipcTrackClipDelete = (
  bvid: string,
  cid: number,
  scope?: ClipScope,
) => invoke<void>("track_clip_delete", { bvid, cid, scope: scope ?? null });
export const ipcTrackClipListBvids = () =>
  isTauriEnv() ? invoke<string[]>("track_clip_list_bvids") : Promise.resolve([]);
export const ipcPlayerGetSnapshot = () =>
  isTauriEnv() ? invoke<PlaybackSnapshot>("player_get_snapshot") : Promise.resolve(null);
export const ipcPlayerGetQueue = () =>
  isTauriEnv() ? invoke<QueueSnapshot>("player_get_queue") : Promise.resolve(null);
export const ipcProbeQuality = (bvid: string, cid: number, pref: AudioQualityPref = "auto_max") =>
  invoke<AudioQualityInfo>("player_probe_quality", { bvid, cid, pref });
export interface HistoryPage {
  entries: PlayHistoryEntry[];
  total: number;
  tracks: number;
  owners: number;
  through_id: number;
  page: number;
  pages: number;
}
export const ipcHistoryPage = (search: string, page: number, throughId: number | null) =>
  isTauriEnv() ? invoke<HistoryPage>("history_page", { search, page, throughId })
    : Promise.resolve<HistoryPage>({ entries: [], total: 0, tracks: 0, owners: 0, through_id: 0, page: 1, pages: 1 });
export const ipcHistoryDelete = (ids: number[], all: boolean, throughId: number) =>
  invoke<number>("history_delete", { ids, all, throughId });

// ---- Search & video ----
export const ipcSearchBili = (keyword: string, page = 1, scope?: string) =>
  invoke<SearchResultPage>("search_bili", { keyword, page, scope: scope ?? null });
export const ipcSearchCancel = (scope?: string) =>
  isTauriEnv()
    ? invoke<void>("search_cancel", { scope: scope ?? null })
    : Promise.resolve();
export const ipcResolveBiliInput = (input: string) =>
  invoke<ResolvedBiliInput>("resolve_bili_input", { input });
export const ipcResolveBiliVideo = (input: string) =>
  invoke<ResolvedBiliVideo>("resolve_bili_video", { input });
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
export const ipcLyricsPreviewRefresh = (
  bvid: string,
  cid: number,
  title: string,
  ownerName: string,
) =>
  invoke<LyricsCandidate[]>("lyrics_preview_refresh", { bvid, cid, title, ownerName });
export const ipcLyricsPreferences = (order:string[]|null,lock:[string,string]|null) =>
  invoke<void>("lyrics_preferences",{order,lock});
export const ipcLyricsSearchCandidates = (query: string, artist?: string) =>
  invoke<LyricsCandidate[]>("lyrics_search_candidates", { query, artist: artist ?? null });
export const ipcLyricsSelectCandidate = (trackKey: string, candidate: LyricsCandidate) =>
  invoke<LyricsEntry>("lyrics_select_candidate", { trackKey, candidate });
export const ipcLyricsSetOffset = (trackKey: string, offsetMs: number) =>
  invoke<void>("lyrics_set_offset", { trackKey, offsetMs });
export const ipcLyricsImportLrc = (trackKey: string, content: string, note?: string) =>
  invoke<LyricsEntry>("lyrics_import_lrc", { trackKey, content, note: note ?? null });
export const ipcLyricsListRevisions = (trackKey: string) =>
  invoke<LyricsRevision[]>("lyrics_list_revisions", { trackKey });
export const ipcLyricsRestoreRevision = (trackKey: string, revisionId: number) =>
  invoke<LyricsEntry>("lyrics_restore_revision", { trackKey, revisionId });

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
export const ipcPerfMonitorEnabled = () => invoke<boolean>("perf_monitor_enabled");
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
export const ipcThemeRollback = (id:string) => invoke<ThemeManifest>("theme_rollback",{id});
export const ipcThemeInstallFromUrl = (url: string, sourceId:string, applyImmediately = true) =>
  invoke<ThemeManifest>("theme_install_from_url", { url, sourceId, applyImmediately });

// ---- App Auto-Update Check (U01) ----
export const ipcUpdateGetStatus = (): Promise<UpdateStatusSnapshot | null> =>
  isTauriEnv() ? invoke<UpdateStatusSnapshot>("update_get_status") : Promise.resolve(null);
export const ipcUpdateSetEnabled = (enabled: boolean) =>
  invoke<UpdateStatusSnapshot>("update_set_enabled", { enabled });
export const ipcUpdateCheckNow = () =>
  invoke<UpdateStatusSnapshot>("update_check_now");
export const ipcUpdateDismissPrompt = () =>
  invoke<UpdateStatusSnapshot>("update_dismiss_prompt");
export const ipcUpdateOpenReleasePage = () =>
  invoke<string>("update_open_release_page");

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
function subscribe<T>(command: string, channel: Channel<T>, binary = false) {
  let stopped = false;
  const onFrame = channel.onmessage;
  let received = 0;
  channel.onmessage = (frame) => {
    if (stopped) return;
    if (binary && ++received % 8 === 0) void invoke("stream_ack", { id: channel.id });
    onFrame(frame);
  };
  const ready = invoke(command, { channel }).catch(() => {
    if (!stopped) console.warn("Sonora stream unavailable", command);
  });
  return () => {
    if (stopped) return;
    stopped = true;
    channel.onmessage = () => {};
    void ready.then(() => invoke("unsubscribe_stream", { id: channel.id })).catch(() => {});
  };
}

export function startPlaybackTickStream(): () => void {
  if (!isTauriEnv()) return () => {};
  const channel = new Channel<ArrayBuffer>();
  channel.onmessage = (raw) => {
    const view = toDataView(raw);
    if (!view || view.byteLength < 17) return;
    const pos = Number(view.getBigUint64(0, true));
    const buf = Number(view.getBigUint64(8, true));
    const state = view.getUint8(16);
    if (!awaitingPlayback()) publishTick(pos, buf, state);
  };
  return subscribe("subscribe_playback_tick", channel, true);
}

/**
 * Starts the 60Hz binary 128-byte FFT spectrum channel piping frames straight into `liveBus`.
 */
export function startSpectrumStream(): () => void {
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
  return subscribe("subscribe_spectrum", channel, true);
}

export function startSyncEventStream(onEvent: (event: SyncEvent) => void): () => void {
  if (!isTauriEnv()) return () => {};
  const channel = new Channel<SyncEvent>();
  channel.onmessage = onEvent;
  return subscribe("subscribe_sync_events", channel);
}
