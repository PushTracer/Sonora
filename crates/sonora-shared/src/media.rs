use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ColorPalette {
    pub primary: String,
    pub secondary: String,
    pub mesh: [String; 5],
    pub is_light: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FolderKind {
    Created,
    Collected,
    Season,
}

impl FolderKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Collected => "collected",
            Self::Season => "season",
        }
    }

    pub fn from_db_str(s: &str) -> Self {
        match s {
            "collected" => Self::Collected,
            "season" => Self::Season,
            _ => Self::Created,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FavFolder {
    pub media_id: i64,
    pub owner_mid: i64,
    #[serde(default)]
    pub account_mid: i64,
    pub kind: FolderKind,
    pub title: String,
    pub intro: String,
    pub cover_url: Option<String>,
    pub cover_hash: Option<String>,
    pub media_count: i64,
    pub is_private: bool,
    #[serde(default)]
    pub is_default: bool,
    pub sort_order: i64,
    pub synced_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Track {
    pub bvid: String,
    pub aid: i64,
    pub title: String,
    pub owner_mid: i64,
    pub owner_name: String,
    pub cover_url: String,
    pub cover_hash: Option<String>,
    pub duration_sec: i64,
    pub page_count: i64,
    pub is_invalid: bool,
    pub palette: Option<ColorPalette>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackPart {
    pub bvid: String,
    pub cid: i64,
    pub page_num: i64,
    pub part_title: String,
    pub duration_sec: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderTrackItem {
    pub track: Track,
    pub position: i64,
    pub fav_time: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalPlaylist {
    pub id: String,
    pub title: String,
    pub description: String,
    pub cover_hash: Option<String>,
    pub item_count: i64,
    #[serde(default)]
    pub is_default: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalPlaylistItem {
    #[serde(default)]
    pub item_id: String,
    pub playlist_id: String,
    pub bvid: String,
    pub cid: i64,
    #[serde(default)]
    pub segment_id: Option<String>,
    pub custom_title: Option<String>,
    #[serde(default)]
    pub custom_artist: Option<String>,
    #[serde(default)]
    pub custom_album: Option<String>,
    #[serde(default)]
    pub custom_cover_hash: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub position: i64,
    pub added_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LyricsEntry {
    pub track_key: String,
    pub source: String,
    pub format: String,
    pub content: String,
    pub offset_ms: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LyricsRevision {
    pub id: i64,
    pub track_key: String,
    pub source: String,
    pub format: String,
    pub content: String,
    pub offset_ms: i64,
    pub note: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayHistoryEntry {
    pub id: i64,
    pub bvid: String,
    pub cid: i64,
    pub title: String,
    pub owner_name: String,
    pub cover_hash: Option<String>,
    pub played_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResultPage {
    pub items: Vec<Track>,
    pub page: u32,
    pub page_size: u32,
    pub total: u64,
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ResolvedBiliInput {
    Bvid { bvid: String, page: Option<u32> },
    Aid { aid: i64, page: Option<u32> },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedBiliVideo {
    pub input: ResolvedBiliInput,
    pub track: Track,
    pub parts: Vec<TrackPart>,
    /// 1-based page requested in the input link/ID, if any.
    pub requested_page: Option<u32>,
    /// Matched part (or P1 when `requested_page` is `None`); `None` when `page_out_of_range` is true.
    pub selected_part: Option<TrackPart>,
    /// True when `requested_page` was out of bounds (e.g. `p=0` or `p > parts.len()`).
    pub page_out_of_range: bool,
    /// Human-readable warning message when `page_out_of_range` is true.
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LyricLine {
    pub time_ms: u64,
    pub text: String,
    pub translation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LyricsCandidate {
    #[serde(default)]
    pub confidence: u8,
    pub id: String,
    pub source: String,
    pub title: String,
    pub artist: String,
    pub duration_sec: Option<i64>,
    pub synced_lyrics: Option<String>,
    pub plain_lyrics: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalPlaylistTrackView {
    #[serde(default)]
    pub item_id: String,
    pub position: i64,
    #[serde(default)]
    pub segment_id: Option<String>,
    pub custom_title: Option<String>,
    #[serde(default)]
    pub custom_artist: Option<String>,
    #[serde(default)]
    pub custom_album: Option<String>,
    #[serde(default)]
    pub custom_cover_hash: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub added_at: i64,
    pub cid: i64,
    pub track: Track,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioCacheEntry {
    pub cache_key: String,
    pub file_path: String,
    pub total_bytes: i64,
    pub cached_bytes: i64,
    pub chunk_bitmap: Vec<u8>,
    pub last_access_at: i64,
    #[serde(default)]
    pub resource_etag: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportPlaylistItem {
    #[serde(default)]
    pub item_id: Option<String>,
    pub track: Track,
    pub cid: i64,
    #[serde(default)]
    pub segment_id: Option<String>,
    pub custom_title: Option<String>,
    #[serde(default)]
    pub custom_artist: Option<String>,
    #[serde(default)]
    pub custom_album: Option<String>,
    #[serde(default)]
    pub custom_cover_hash: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum LocalLibrarySortBy {
    #[default]
    AddedAtDesc,
    AddedAtAsc,
    PlayCountDesc,
    PlayCountAsc,
    OwnerNameAsc,
    OwnerNameDesc,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LocalLibrarySearchQuery {
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub playlist_id: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub owner_name: Option<String>,
    #[serde(default)]
    pub part: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub sort_by: LocalLibrarySortBy,
    #[serde(default)]
    pub page: u32,
    #[serde(default)]
    pub page_size: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalLibrarySearchHit {
    pub item_id: String,
    pub playlist_id: String,
    pub playlist_title: String,
    pub position: i64,
    pub cid: i64,
    pub segment_id: Option<String>,
    pub custom_title: Option<String>,
    pub custom_artist: Option<String>,
    pub custom_album: Option<String>,
    #[serde(default)]
    pub custom_cover_hash: Option<String>,
    pub tags: Vec<String>,
    pub part_title: Option<String>,
    pub part_num: Option<i64>,
    pub added_at: i64,
    pub play_count: i64,
    pub track: Track,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalLibrarySearchResult {
    pub items: Vec<LocalLibrarySearchHit>,
    pub total: u64,
    pub page: u32,
    pub page_size: u32,
    pub has_more: bool,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlaylistItemMetadataPatch {
    pub custom_title: Option<String>,
    pub custom_artist: Option<String>,
    pub custom_album: Option<String>,
    pub custom_cover_hash: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomCoverUploadResult {
    pub cover_hash: String,
    pub palette: Option<ColorPalette>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TagSummary {
    pub tag: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateGroup {
    pub group_key: String,
    pub playlist_id: String,
    pub playlist_title: String,
    pub bvid: String,
    pub cid: i64,
    pub segment_id: Option<String>,
    pub clip_signature: String,
    pub recommended_keep_item_id: String,
    pub items: Vec<LocalPlaylistTrackView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateMergeResult {
    pub playlist_id: String,
    pub kept_item: LocalPlaylistItem,
    pub previous_kept_item: LocalPlaylistItem,
    pub removed_items: Vec<LocalPlaylistItem>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SmartPlaylistMatchMode {
    #[default]
    All,
    Any,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SmartRuleField {
    Title,
    Artist,
    Album,
    OwnerName,
    Tag,
    PlaylistId,
    DurationSec,
    PlayCount,
    AddedWithinDays,
    HasClip,
    IsFavorited,
    IsMultiPart,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SmartRuleOp {
    Contains,
    NotContains,
    Equals,
    NotEquals,
    Gt,
    Gte,
    Lt,
    Lte,
    IsTrue,
    IsFalse,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SmartPlaylistRule {
    pub field: SmartRuleField,
    pub op: SmartRuleOp,
    #[serde(default)]
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SmartPlaylistRuleSet {
    #[serde(default)]
    pub match_mode: SmartPlaylistMatchMode,
    #[serde(default)]
    pub rules: Vec<SmartPlaylistRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SmartPlaylist {
    pub id: String,
    pub title: String,
    pub description: String,
    pub rule_set: SmartPlaylistRuleSet,
    pub sort_by: LocalLibrarySortBy,
    pub limit_count: Option<u32>,
    pub matched_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SchemaMigrationRecord {
    pub version: i64,
    pub name: String,
    pub applied_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderPreviewPage {
    pub items: Vec<FolderTrackItem>,
    pub page: u32,
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocalFavoriteEntry {
    pub bvid: String,
    pub cid: i64,
    pub aid: i64,
    pub added_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FavoriteStateSnapshot {
    pub local_bvids: Vec<String>,
    pub remote_default_folder: Option<FavFolder>,
    pub remote_bvids: Vec<String>,
    pub sync_remote_on_heart: bool,
    pub account_mid: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeartToggleResult {
    pub bvid: String,
    pub local_favorited: bool,
    pub remote_attempted: bool,
    pub remote_favorited: Option<bool>,
    pub remote_error: Option<String>,
    pub remote_folder_title: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FavSyncCheckpointStatus {
    #[default]
    InProgress,
    Paused,
    Failed,
    Completed,
}

impl FavSyncCheckpointStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::InProgress => "in_progress",
            Self::Paused => "paused",
            Self::Failed => "failed",
            Self::Completed => "completed",
        }
    }

    pub fn from_db_str(s: &str) -> Self {
        match s {
            "paused" => Self::Paused,
            "failed" => Self::Failed,
            "completed" => Self::Completed,
            _ => Self::InProgress,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FavSyncCheckpoint {
    pub account_mid: i64,
    pub media_id: i64,
    pub kind: FolderKind,
    pub target_playlist_id: Option<String>,
    pub last_completed_page: u32,
    pub has_more: bool,
    pub staged_count: usize,
    pub status: FavSyncCheckpointStatus,
    pub last_error: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncMetadataConflict {
    pub item_id: Option<String>,
    pub bvid: String,
    pub local_title: String,
    pub remote_title: String,
    pub local_custom_title: Option<String>,
    pub local_custom_artist: Option<String>,
    pub local_custom_album: Option<String>,
    pub local_tags: Vec<String>,
    pub remote_is_invalid: bool,
    pub local_is_invalid: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncRemovedCandidate {
    pub item_id: Option<String>,
    pub bvid: String,
    pub cid: i64,
    pub title: String,
    pub owner_name: String,
    pub has_local_custom_fields: bool,
    pub has_clips: bool,
    pub has_lyrics: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FavSyncPreview {
    pub account_mid: i64,
    pub media_id: i64,
    pub kind: FolderKind,
    pub folder_title: String,
    pub target_playlist_id: Option<String>,
    pub complete: bool,
    pub loaded_pages: u32,
    pub total_staged: usize,
    pub has_more: bool,
    pub last_error: Option<String>,
    pub to_add: Vec<FolderTrackItem>,
    pub remote_removed: Vec<SyncRemovedCandidate>,
    pub metadata_conflicts: Vec<SyncMetadataConflict>,
    pub invalid_remote: Vec<FolderTrackItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FavSyncApplyOptions {
    pub media_id: i64,
    pub target_playlist_id: Option<String>,
    pub add_new: bool,
    pub remove_missing_from_playlist: bool,
    pub preserve_local_custom_fields: bool,
    #[serde(default)]
    pub skip_invalid_new: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FavSyncApplyResult {
    pub media_id: i64,
    pub added_count: usize,
    pub removed_count: usize,
    pub updated_count: usize,
    pub preserved_custom_count: usize,
    pub deletion_skipped_incomplete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InvalidTrackEntry {
    pub bvid: String,
    pub cid: i64,
    pub title: String,
    pub owner_name: String,
    pub duration_sec: i64,
    pub playlist_ids: Vec<String>,
    pub item_ids: Vec<String>,
    pub has_clips: bool,
    pub has_lyrics: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InvalidScanReport {
    pub scanned_count: usize,
    pub invalid_items: Vec<InvalidTrackEntry>,
    pub check_failed_bvids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackReplacementPreview {
    pub old_bvid: String,
    pub old_cid: i64,
    pub old_title: String,
    pub old_duration_sec: i64,
    pub new_track: Track,
    pub new_parts: Vec<TrackPart>,
    pub selected_part: Option<TrackPart>,
    pub page_out_of_range: bool,
    pub page_warning: Option<String>,
    pub duration_diff_sec: i64,
    pub affected_playlist_items: usize,
    pub existing_clip_segments: Vec<TrackClipSegment>,
    pub migrated_clip_segments: Vec<TrackClipSegment>,
    pub clip_clamped_warning: bool,
    pub has_default_clip: bool,
    pub has_lyrics_cache: bool,
    pub has_lyrics_user_draft: bool,
    pub lyrics_revisions_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackReplacementResult {
    pub old_bvid: String,
    pub old_cid: i64,
    pub new_bvid: String,
    pub new_cid: i64,
    pub updated_items_count: usize,
    pub migrated_clips_count: usize,
    pub migrated_lyrics_entries: usize,
    pub migrated_lyrics_drafts: usize,
    pub migrated_lyrics_revisions: usize,
    pub clip_clamped: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ClipScope {
    /// Applies only to the exact `(bvid, cid)` part (`cid > 0`).
    Part,
    /// Explicit default clip (`bvid:0`) inherited by parts that have no exact clip.
    Default,
    /// Entire video across all parts and the default entry (used for explicit clear-all).
    AllVideo,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrackClipSegment {
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrackClip {
    pub track_key: String,
    pub bvid: String,
    pub cid: i64,
    pub segments: Vec<TrackClipSegment>,
    pub updated_at: i64,
}

/// Clamps segments to optional `max_duration_ms`, drops segments shorter than 500ms,
/// sorts by `start_ms`, and merges overlapping or adjacent (<=100ms gap) segments.
pub fn normalize_clip_segments_clamped(
    segments: Vec<TrackClipSegment>,
    max_duration_ms: Option<u64>,
) -> Vec<TrackClipSegment> {
    let clamped: Vec<TrackClipSegment> = match max_duration_ms {
        Some(max_ms) if max_ms > 0 => segments
            .into_iter()
            .map(|s| TrackClipSegment {
                start_ms: s.start_ms.min(max_ms),
                end_ms: s.end_ms.min(max_ms),
            })
            .collect(),
        _ => segments,
    };
    normalize_clip_segments(clamped)
}

/// Drops segments shorter than 500ms, sorts by `start_ms`, and merges overlapping or adjacent (<=100ms gap) segments.
pub fn normalize_clip_segments(segments: Vec<TrackClipSegment>) -> Vec<TrackClipSegment> {
    let mut valid: Vec<TrackClipSegment> = segments
        .into_iter()
        .filter(|s| s.end_ms > s.start_ms && s.end_ms.saturating_sub(s.start_ms) >= 500)
        .collect();
    valid.sort_by_key(|s| (s.start_ms, s.end_ms));

    let mut merged: Vec<TrackClipSegment> = Vec::with_capacity(valid.len());
    for seg in valid {
        if let Some(last) = merged.last_mut() {
            if seg.start_ms <= last.end_ms.saturating_add(100) {
                last.end_ms = last.end_ms.max(seg.end_ms);
                continue;
            }
        }
        merged.push(seg);
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_clip_segments_sorts_merges_and_filters_short() {
        let input = vec![
            TrackClipSegment {
                start_ms: 10_000,
                end_ms: 20_000,
            },
            TrackClipSegment {
                start_ms: 500,
                end_ms: 800,
            }, // 300ms -> dropped
            TrackClipSegment {
                start_ms: 20_080,
                end_ms: 30_000,
            }, // gap 80ms -> merged
            TrackClipSegment {
                start_ms: 50_000,
                end_ms: 60_000,
            },
            TrackClipSegment {
                start_ms: 55_000,
                end_ms: 70_000,
            }, // overlap -> merged
            TrackClipSegment {
                start_ms: 40_000,
                end_ms: 39_000,
            }, // reversed -> dropped
        ];
        let out = normalize_clip_segments(input);
        assert_eq!(
            out,
            vec![
                TrackClipSegment {
                    start_ms: 10_000,
                    end_ms: 30_000
                },
                TrackClipSegment {
                    start_ms: 50_000,
                    end_ms: 70_000
                },
            ]
        );
    }
}
