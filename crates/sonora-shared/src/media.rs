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
    pub kind: FolderKind,
    pub title: String,
    pub intro: String,
    pub cover_url: Option<String>,
    pub cover_hash: Option<String>,
    pub media_count: i64,
    pub is_private: bool,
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
    pub playlist_id: String,
    pub bvid: String,
    pub cid: i64,
    pub custom_title: Option<String>,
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LyricLine {
    pub time_ms: u64,
    pub text: String,
    pub translation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LyricsCandidate {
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
    pub position: i64,
    pub custom_title: Option<String>,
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportPlaylistItem {
    pub track: Track,
    pub cid: i64,
    pub custom_title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderPreviewPage {
    pub items: Vec<FolderTrackItem>,
    pub page: u32,
    pub has_more: bool,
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
            TrackClipSegment { start_ms: 10_000, end_ms: 20_000 },
            TrackClipSegment { start_ms: 500, end_ms: 800 }, // 300ms -> dropped
            TrackClipSegment { start_ms: 20_080, end_ms: 30_000 }, // gap 80ms -> merged
            TrackClipSegment { start_ms: 50_000, end_ms: 60_000 },
            TrackClipSegment { start_ms: 55_000, end_ms: 70_000 }, // overlap -> merged
            TrackClipSegment { start_ms: 40_000, end_ms: 39_000 }, // reversed -> dropped
        ];
        let out = normalize_clip_segments(input);
        assert_eq!(
            out,
            vec![
                TrackClipSegment { start_ms: 10_000, end_ms: 30_000 },
                TrackClipSegment { start_ms: 50_000, end_ms: 70_000 },
            ]
        );
    }
}
