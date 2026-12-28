pub mod floating;
pub mod install;
pub mod lyrics;
pub mod media;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sonora_audio::AudioCommand;
use sonora_bili::clean_music_title;
use sonora_shared::{
    builtin_default_theme, builtin_themes, sanitize_theme_id, validate_and_normalize_manifest,
    AccountInfo, AppSettings, AudioDeviceInfo, AudioDeviceStatus, AudioQualityInfo,
    AudioQualityPref, AuthSessionSnapshot, CacheStats, ClipScope, CustomCoverUploadResult,
    DuplicateGroup, DuplicateMergeResult, EqSettings, FavFolder, FavSyncApplyOptions,
    FavSyncApplyResult, FavSyncCheckpoint, FavSyncPreview, FavoriteStateSnapshot, FolderKind,
    FolderPreviewPage, FolderTrackItem, HeartToggleResult, ImportPlaylistItem, InvalidScanReport,
    LocalLibrarySearchQuery, LocalLibrarySearchResult, LocalLibrarySortBy, LocalPlaylist,
    LocalPlaylistItem, LocalPlaylistTrackView, LoudnessMode, LyricsCandidate, LyricsEntry,
    LyricsRevision, PerfMetrics, PlayHistoryEntry, PlayMode, PlayableTrack, PlaybackSnapshot,
    PlaylistItemMetadataPatch, QrPollStatus, QrSession, QueueSnapshot, ResolvedBiliInput,
    ResolvedBiliVideo, SearchResultPage, SmartPlaylist, SmartPlaylistRuleSet, SonoraError,
    SyncEvent, TagSummary, ThemeCatalogResult, ThemeManifest, ThemePluginSource, Track, TrackClip,
    TrackClipSegment, TrackPart, TrackReplacementPreview, TrackReplacementResult,
    UpdateStatusSnapshot,
};
use sonora_store::{cover_hash, CoverSize};
use tauri::window::Color;
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tracing::warn;

use crate::AppState;

#[derive(Serialize)]
pub struct PingResponse {
    pub status: &'static str,
    pub version: &'static str,
    pub engine: &'static str,
}

#[derive(Serialize)]
pub struct VideoPartsResponse {
    pub track: Track,
    pub parts: Vec<TrackPart>,
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[derive(Serialize)]
pub struct PlaylistSyncLinkInfo {
    pub account_mid: i64,
    pub media_id: i64,
    pub kind: FolderKind,
    pub folder_title: String,
    pub last_synced_at: i64,
}

#[tauri::command]
pub fn ping() -> PingResponse {
    PingResponse {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
        engine: "sonora-rust",
    }
}

// ---- Auth (L05 lifecycle) ----

#[tauri::command]
pub async fn auth_qr_generate(state: State<'_, AppState>) -> Result<QrSession, SonoraError> {
    state.auth.generate_qr().await
}

#[tauri::command]
pub async fn auth_qr_poll(
    state: State<'_, AppState>,
    qrcode_key: String,
) -> Result<QrPollStatus, SonoraError> {
    let res = state.auth.poll_qr(&qrcode_key).await?;
    if matches!(res, QrPollStatus::Success { .. }) {
        let fav_sync = state.fav_sync.clone();
        tauri::async_runtime::spawn(async move {
            let _ = fav_sync.ensure_remote_default_folder().await;
        });
    }
    Ok(res)
}

#[tauri::command]
pub async fn auth_qr_cancel(state: State<'_, AppState>) -> Result<(), SonoraError> {
    state.auth.cancel_qr().await;
    Ok(())
}

#[tauri::command]
pub async fn auth_get_account(
    state: State<'_, AppState>,
) -> Result<Option<AccountInfo>, SonoraError> {
    state.auth.get_account().await
}

#[tauri::command]
pub async fn auth_get_session(
    state: State<'_, AppState>,
) -> Result<AuthSessionSnapshot, SonoraError> {
    Ok(state.auth.get_session().await)
}

#[tauri::command]
pub async fn auth_verify_session(
    state: State<'_, AppState>,
) -> Result<AuthSessionSnapshot, SonoraError> {
    let snap = state.auth.verify_session().await;
    if snap.state == sonora_shared::AuthLifecycleState::Verified {
        let _ = state.fav_sync.ensure_remote_default_folder().await;
    }
    Ok(snap)
}

fn require_main(window: &tauri::WebviewWindow) -> Result<(), SonoraError> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err(SonoraError::InvalidInput("仅主窗口可管理本地数据".into()))
    }
}

#[tauri::command]
pub async fn auth_logout(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> Result<(), SonoraError> {
    require_main(&window)?;
    state.auth.logout().await
}

// ---- Favorite folders, local/remote hearts & incremental sync (L04) ----

#[tauri::command]
pub async fn fav_get_favorite_state(
    state: State<'_, AppState>,
) -> Result<FavoriteStateSnapshot, SonoraError> {
    state.fav_sync.get_favorite_state().await
}

#[tauri::command]
pub async fn fav_set_sync_remote_on_heart(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), SonoraError> {
    state.fav_sync.set_sync_remote_on_heart(enabled).await
}

#[tauri::command]
pub async fn fav_toggle_heart(
    state: State<'_, AppState>,
    bvid: String,
    cid: Option<i64>,
    aid: Option<i64>,
    sync_remote: Option<bool>,
) -> Result<HeartToggleResult, SonoraError> {
    state
        .fav_sync
        .toggle_heart(&bvid, cid.unwrap_or(0), aid.unwrap_or(0), sync_remote)
        .await
}

#[tauri::command]
pub async fn fav_toggle_remote_default(
    state: State<'_, AppState>,
    bvid: String,
    aid: Option<i64>,
    desired: Option<bool>,
) -> Result<HeartToggleResult, SonoraError> {
    state
        .fav_sync
        .toggle_remote_default_favorite(&bvid, aid.unwrap_or(0), desired)
        .await
}

/// Fetches the user's Bilibili folders on demand for the Import modal without polluting the music sidebar.
#[tauri::command]
pub async fn fav_fetch_remote_folders(
    state: State<'_, AppState>,
) -> Result<Vec<FavFolder>, SonoraError> {
    state.fav_sync.sync_remote_folders().await
}

/// Fetches a single page of tracks inside a Bilibili folder or collected UGC season for fast progressive preview.
/// Only caches track metadata in SQLite (no cover image downloads).
#[tauri::command]
pub async fn fav_preview_remote_folder_page(
    state: State<'_, AppState>,
    media_id: i64,
    kind: FolderKind,
    page: u32,
) -> Result<FolderPreviewPage, SonoraError> {
    let page = page.max(1);
    let (mut items, has_more) = if kind == FolderKind::Season {
        state.bili.list_season_resources(media_id, page).await?
    } else {
        state.bili.list_folder_resources(media_id, page).await?
    };

    for item in &mut items {
        if !item.track.cover_url.is_empty() {
            item.track.cover_hash = Some(cover_hash(&item.track.cover_url));
        }
    }

    if !items.is_empty() {
        let tracks: Vec<Track> = items.iter().map(|i| i.track.clone()).collect();
        state.db.upsert_tracks_batch(&tracks).await?;
    }

    Ok(FolderPreviewPage {
        items,
        page,
        has_more,
    })
}

/// Fetches tracks inside a single Bilibili folder for curation preview (caches cover metadata in `tracks`).
/// Tolerates transient errors on later pages by returning items loaded so far.
#[tauri::command]
pub async fn fav_preview_remote_folder(
    state: State<'_, AppState>,
    media_id: i64,
) -> Result<Vec<FolderTrackItem>, SonoraError> {
    let mut all_items: Vec<FolderTrackItem> = Vec::new();
    let mut page = 1u32;
    loop {
        match state.bili.list_folder_resources(media_id, page).await {
            Ok((batch, has_more)) => {
                all_items.extend(batch);
                if !has_more || page >= 25 {
                    break;
                }
                page += 1;
            }
            Err(e) => {
                if page == 1 {
                    return Err(e);
                }
                warn!("stopping folder preview at page {page} after error: {e}");
                break;
            }
        }
    }

    for item in &mut all_items {
        if !item.track.cover_url.is_empty() {
            item.track.cover_hash = Some(cover_hash(&item.track.cover_url));
        }
    }

    if !all_items.is_empty() {
        let tracks: Vec<Track> = all_items.iter().map(|i| i.track.clone()).collect();
        state.db.upsert_tracks_batch(&tracks).await?;
    }
    Ok(all_items)
}

#[tauri::command]
pub async fn fav_list_folders(state: State<'_, AppState>) -> Result<Vec<FavFolder>, SonoraError> {
    state.fav_sync.list_cached_folders().await
}

#[tauri::command]
pub async fn fav_sync_now(state: State<'_, AppState>) -> Result<Vec<FavFolder>, SonoraError> {
    state.fav_sync.sync_remote_folders().await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn fav_sync_folder_incremental(
    state: State<'_, AppState>,
    media_id: i64,
    kind: FolderKind,
    folder_title: String,
    target_playlist_id: Option<String>,
    reset: Option<bool>,
    max_pages: Option<u32>,
) -> Result<FavSyncPreview, SonoraError> {
    state
        .fav_sync
        .sync_folder_incremental(
            media_id,
            kind,
            &folder_title,
            target_playlist_id,
            reset.unwrap_or(false),
            max_pages,
        )
        .await
}

#[tauri::command]
pub async fn fav_sync_get_checkpoint(
    state: State<'_, AppState>,
    media_id: i64,
) -> Result<Option<FavSyncCheckpoint>, SonoraError> {
    state.fav_sync.get_sync_checkpoint(media_id).await
}

#[tauri::command]
pub async fn fav_sync_apply_preview(
    state: State<'_, AppState>,
    options: FavSyncApplyOptions,
) -> Result<FavSyncApplyResult, SonoraError> {
    state.fav_sync.apply_sync_preview(&options).await
}

#[tauri::command]
pub async fn fav_sync_discard_checkpoint(
    state: State<'_, AppState>,
    media_id: i64,
) -> Result<(), SonoraError> {
    state.fav_sync.discard_sync_checkpoint(media_id).await
}

#[tauri::command]
pub async fn playlist_set_sync_link(
    state: State<'_, AppState>,
    playlist_id: String,
    media_id: i64,
    kind: FolderKind,
    folder_title: String,
) -> Result<(), SonoraError> {
    let mid = state.auth.require_authenticated_mid().await?;
    state
        .db
        .set_playlist_sync_link(&playlist_id, mid, media_id, kind, &folder_title, now_secs())
        .await
}

#[tauri::command]
pub async fn playlist_get_sync_link(
    state: State<'_, AppState>,
    playlist_id: String,
) -> Result<Option<PlaylistSyncLinkInfo>, SonoraError> {
    let link = state.db.get_playlist_sync_link(&playlist_id).await?;
    let active_mid = state.auth.active_account_mid().await;
    Ok(link.and_then(
        |(account_mid, media_id, kind, folder_title, last_synced_at)| {
            // Enforce account isolation: only surface sync link belonging to the active account.
            if active_mid.is_some_and(|m| m != account_mid) {
                return None;
            }
            Some(PlaylistSyncLinkInfo {
                account_mid,
                media_id,
                kind,
                folder_title,
                last_synced_at,
            })
        },
    ))
}

#[tauri::command]
pub async fn library_scan_invalid_tracks(
    state: State<'_, AppState>,
    playlist_id: Option<String>,
    check_remote: Option<bool>,
) -> Result<InvalidScanReport, SonoraError> {
    let (token_id, cancel_rx) = state.search_cancel.begin("invalid_scan");
    let res = state
        .fav_sync
        .scan_invalid_tracks(
            playlist_id.as_deref(),
            check_remote.unwrap_or(true),
            Some(cancel_rx),
        )
        .await;
    state.search_cancel.finish("invalid_scan", token_id);
    res
}

#[tauri::command]
pub async fn library_preview_replace_track(
    state: State<'_, AppState>,
    old_bvid: String,
    old_cid: i64,
    new_input: String,
    explicit_new_cid: Option<i64>,
) -> Result<TrackReplacementPreview, SonoraError> {
    state
        .fav_sync
        .preview_replace_track(&old_bvid, old_cid, &new_input, explicit_new_cid)
        .await
}

#[tauri::command]
pub async fn undo_replacement(state: State<'_, AppState>) -> Result<usize, SonoraError> {
    state.db.undo_replacement().await
}

#[tauri::command]
pub async fn library_replace_track(
    state: State<'_, AppState>,
    old_bvid: String,
    old_cid: i64,
    new_input: String,
    explicit_new_cid: Option<i64>,
    migrate_clips: Option<bool>,
    migrate_lyrics: Option<bool>,
) -> Result<TrackReplacementResult, SonoraError> {
    state
        .fav_sync
        .apply_replace_track(
            &old_bvid,
            old_cid,
            &new_input,
            explicit_new_cid,
            migrate_clips.unwrap_or(true),
            migrate_lyrics.unwrap_or(true),
        )
        .await
}

#[tauri::command]
pub async fn fav_get_folder_tracks(
    state: State<'_, AppState>,
    media_id: i64,
    sync_remote: bool,
) -> Result<Vec<FolderTrackItem>, SonoraError> {
    if !sync_remote {
        return state.db.get_folder_tracks(media_id).await;
    }

    let mut all_items: Vec<FolderTrackItem> = Vec::new();
    let mut page = 1u32;
    loop {
        let (batch, has_more) = state.bili.list_folder_resources(media_id, page).await?;
        all_items.extend(batch);
        if !has_more || page >= 25 {
            break;
        }
        page += 1;
    }

    for item in &mut all_items {
        if !item.track.cover_url.is_empty() {
            item.track.cover_hash = Some(cover_hash(&item.track.cover_url));
        }
    }

    state.db.replace_folder_tracks(media_id, &all_items).await?;

    let artwork = state.artwork.clone();
    let db = state.db.clone();
    let warm_list: Vec<(String, String)> = all_items
        .iter()
        .take(16)
        .filter(|i| !i.track.is_invalid && !i.track.cover_url.is_empty())
        .map(|i| (i.track.bvid.clone(), i.track.cover_url.clone()))
        .collect();
    tokio::spawn(async move {
        for (bvid, url) in warm_list {
            if let Ok((hash, _, Some(palette))) =
                artwork.fetch_or_get_cover(&url, CoverSize::Thumb256).await
            {
                let _ = db.update_track_palette(&bvid, &hash, &palette).await;
            }
        }
    });

    let _ = state.sync_tx.send(SyncEvent::FolderTracksSynced {
        media_id,
        count: all_items.len(),
    });
    state.db.get_folder_tracks(media_id).await
}

#[tauri::command]
pub async fn fav_create_folder(
    state: State<'_, AppState>,
    title: String,
    intro: String,
    is_private: bool,
) -> Result<FavFolder, SonoraError> {
    let folder = state.bili.create_folder(&title, &intro, is_private).await?;
    let _ = fav_sync_now(state).await;
    Ok(folder)
}

#[tauri::command]
pub async fn fav_edit_folder(
    state: State<'_, AppState>,
    media_id: i64,
    title: String,
    intro: String,
    is_private: bool,
) -> Result<(), SonoraError> {
    state
        .bili
        .edit_folder(media_id, &title, &intro, is_private)
        .await
}

#[tauri::command]
pub async fn fav_delete_folder(
    state: State<'_, AppState>,
    media_id: i64,
) -> Result<(), SonoraError> {
    state.bili.delete_folder(media_id).await?;
    state.db.delete_fav_folder(media_id).await
}

#[tauri::command]
pub async fn fav_deal_track(
    state: State<'_, AppState>,
    aid: i64,
    add_media_ids: Vec<i64>,
    del_media_ids: Vec<i64>,
) -> Result<(), SonoraError> {
    state
        .bili
        .deal_resource(aid, &add_media_ids, &del_media_ids)
        .await
}

// ---- Local playlists ----

#[tauri::command]
pub async fn playlist_list(state: State<'_, AppState>) -> Result<Vec<LocalPlaylist>, SonoraError> {
    state.db.ensure_default_library(now_secs()).await?;
    state.db.list_local_playlists().await
}

#[tauri::command]
pub async fn playlist_create(
    state: State<'_, AppState>,
    title: String,
    description: String,
) -> Result<LocalPlaylist, SonoraError> {
    let now = now_secs();
    let id = format!(
        "pl_{}_{}",
        now,
        (SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos())
    );
    state
        .db
        .create_local_playlist(&id, &title, &description, now)
        .await
}

#[tauri::command]
pub async fn playlist_get_items(
    state: State<'_, AppState>,
    playlist_id: String,
) -> Result<Vec<LocalPlaylistTrackView>, SonoraError> {
    state.db.get_local_playlist_items(&playlist_id).await
}

#[tauri::command]
pub async fn playlist_add_items(
    state: State<'_, AppState>,
    playlist_id: String,
    items: Vec<LocalPlaylistItem>,
) -> Result<(), SonoraError> {
    let now = now_secs();
    let _ = state
        .db
        .append_local_playlist_items_tx(&playlist_id, &items, false, now)
        .await?;
    Ok(())
}

#[tauri::command]
pub async fn playlist_reorder(
    state: State<'_, AppState>,
    playlist_id: String,
    ordered_positions: Vec<i64>,
) -> Result<(), SonoraError> {
    state
        .db
        .reorder_local_playlist_items(&playlist_id, &ordered_positions)
        .await
}

#[tauri::command]
pub async fn playlist_delete(state: State<'_, AppState>, id: String) -> Result<(), SonoraError> {
    state.db.delete_local_playlist(&id).await
}

#[tauri::command]
pub async fn playlist_rename(
    state: State<'_, AppState>,
    id: String,
    title: String,
) -> Result<(), SonoraError> {
    state
        .db
        .rename_local_playlist(&id, &title, now_secs())
        .await
}

#[tauri::command]
pub async fn playlist_remove_item(
    state: State<'_, AppState>,
    playlist_id: String,
    position: i64,
) -> Result<(), SonoraError> {
    state
        .db
        .remove_local_playlist_item(&playlist_id, position, now_secs())
        .await
}

#[tauri::command]
pub async fn playlist_remove_items_batch(
    state: State<'_, AppState>,
    playlist_id: String,
    positions: Vec<i64>,
) -> Result<Vec<LocalPlaylistItem>, SonoraError> {
    state
        .db
        .remove_local_playlist_items_batch(&playlist_id, &positions, now_secs())
        .await
}

#[tauri::command]
pub async fn playlist_remove_items_by_ids(
    state: State<'_, AppState>,
    playlist_id: String,
    item_ids: Vec<String>,
) -> Result<Vec<LocalPlaylistItem>, SonoraError> {
    state
        .db
        .remove_local_playlist_items_by_ids(&playlist_id, &item_ids, now_secs())
        .await
}

#[tauri::command]
pub async fn library_search_local(
    state: State<'_, AppState>,
    query: LocalLibrarySearchQuery,
) -> Result<LocalLibrarySearchResult, SonoraError> {
    state.db.search_local_library(&query).await
}

#[tauri::command]
pub async fn playlist_restore_items(
    state: State<'_, AppState>,
    playlist_id: String,
    items: Vec<LocalPlaylistItem>,
) -> Result<(), SonoraError> {
    state
        .db
        .restore_local_playlist_items(&playlist_id, &items, now_secs())
        .await
}

#[tauri::command]
pub async fn playlist_update_item_metadata(
    state: State<'_, AppState>,
    item_id: String,
    patch: PlaylistItemMetadataPatch,
) -> Result<LocalPlaylistItem, SonoraError> {
    state
        .db
        .update_local_playlist_item_full_metadata(&item_id, &patch, now_secs())
        .await
}

#[tauri::command]
pub async fn library_upload_custom_cover(
    state: State<'_, AppState>,
    bytes: Vec<u8>,
) -> Result<CustomCoverUploadResult, SonoraError> {
    let (cover_hash, palette) = state.artwork.store_custom_cover_bytes(bytes).await?;
    Ok(CustomCoverUploadResult {
        cover_hash,
        palette: Some(palette),
    })
}

#[tauri::command]
pub async fn library_batch_update_tags(
    state: State<'_, AppState>,
    item_ids: Vec<String>,
    add_tags: Vec<String>,
    remove_tags: Vec<String>,
) -> Result<usize, SonoraError> {
    state
        .db
        .batch_update_playlist_item_tags(&item_ids, &add_tags, &remove_tags, now_secs())
        .await
}

#[tauri::command]
pub async fn library_list_tags(
    state: State<'_, AppState>,
    playlist_id: Option<String>,
) -> Result<Vec<TagSummary>, SonoraError> {
    state.db.list_all_library_tags(playlist_id.as_deref()).await
}

#[tauri::command]
pub async fn library_detect_duplicates(
    state: State<'_, AppState>,
    playlist_id: Option<String>,
) -> Result<Vec<DuplicateGroup>, SonoraError> {
    state
        .db
        .detect_duplicate_playlist_items(playlist_id.as_deref())
        .await
}

#[tauri::command]
pub async fn library_merge_duplicates(
    state: State<'_, AppState>,
    playlist_id: String,
    keep_item_id: String,
    remove_item_ids: Vec<String>,
    merge_metadata: Option<bool>,
) -> Result<DuplicateMergeResult, SonoraError> {
    state
        .db
        .merge_duplicate_playlist_items(
            &playlist_id,
            &keep_item_id,
            &remove_item_ids,
            merge_metadata.unwrap_or(true),
            now_secs(),
        )
        .await
}

#[tauri::command]
pub async fn smart_playlist_list(
    state: State<'_, AppState>,
) -> Result<Vec<SmartPlaylist>, SonoraError> {
    state.db.list_smart_playlists().await
}

#[tauri::command]
pub async fn smart_playlist_create(
    state: State<'_, AppState>,
    title: String,
    description: String,
    rule_set: SmartPlaylistRuleSet,
    sort_by: LocalLibrarySortBy,
    limit_count: Option<u32>,
) -> Result<SmartPlaylist, SonoraError> {
    let now = now_secs();
    let id = format!(
        "spl_{}_{}",
        now,
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos()
    );
    state
        .db
        .create_smart_playlist(
            &id,
            &title,
            &description,
            &rule_set,
            sort_by,
            limit_count,
            now,
        )
        .await
}

#[tauri::command]
pub async fn smart_playlist_update(
    state: State<'_, AppState>,
    id: String,
    title: String,
    description: String,
    rule_set: SmartPlaylistRuleSet,
    sort_by: LocalLibrarySortBy,
    limit_count: Option<u32>,
) -> Result<SmartPlaylist, SonoraError> {
    state
        .db
        .update_smart_playlist(
            &id,
            &title,
            &description,
            &rule_set,
            sort_by,
            limit_count,
            now_secs(),
        )
        .await
}

#[tauri::command]
pub async fn smart_playlist_delete(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), SonoraError> {
    state.db.delete_smart_playlist(&id).await
}

#[tauri::command]
pub async fn smart_playlist_get_items(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<LocalPlaylistTrackView>, SonoraError> {
    state.db.get_smart_playlist_items(&id).await
}

#[tauri::command]
pub async fn smart_playlist_preview(
    state: State<'_, AppState>,
    rule_set: SmartPlaylistRuleSet,
    sort_by: LocalLibrarySortBy,
    limit_count: Option<u32>,
) -> Result<Vec<LocalPlaylistTrackView>, SonoraError> {
    state
        .db
        .evaluate_smart_playlist(&rule_set, sort_by, limit_count)
        .await
}

#[tauri::command]
pub async fn playlist_import_items(
    state: State<'_, AppState>,
    playlist_id: Option<String>,
    new_title: Option<String>,
    items: Vec<ImportPlaylistItem>,
    also_add_to_default: Option<bool>,
) -> Result<LocalPlaylist, SonoraError> {
    if items.is_empty() {
        return Err(SonoraError::InvalidInput(
            "no tracks selected to import".into(),
        ));
    }

    let now = now_secs();
    let enriched: Vec<ImportPlaylistItem> = items
        .into_iter()
        .map(|mut it| {
            if it.track.cover_hash.is_none() && !it.track.cover_url.is_empty() {
                it.track.cover_hash = Some(cover_hash(&it.track.cover_url));
            }
            it
        })
        .collect();

    let new_pl_id = format!(
        "pl_{}_{}",
        now,
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos()
    );

    state
        .db
        .import_playlist_items_atomic(
            playlist_id.as_deref(),
            Some(&new_pl_id),
            new_title.as_deref(),
            &enriched,
            also_add_to_default.unwrap_or(true),
            now,
        )
        .await
}

// ---- Playback engine commands ----

#[tauri::command]
pub async fn player_play_track(
    state: State<'_, AppState>,
    track: PlayableTrack,
    start_ms: Option<u64>,
    request_id: Option<u64>,
) -> Result<(), SonoraError> {
    let settings = state.db.get_settings().await?;
    let mut t = track;
    if t.cover_hash.is_none() && !t.cover_url.is_empty() {
        t.cover_hash = Some(cover_hash(&t.cover_url));
    }
    state.audio.submit(
        AudioCommand::LoadAndPlay {
            track: t,
            start_ms: start_ms.unwrap_or(0),
            quality_pref: settings.quality_pref,
        },
        request_id,
        None,
    )
}

#[tauri::command]
pub async fn player_play_queue(
    state: State<'_, AppState>,
    tracks: Vec<PlayableTrack>,
    start_index: usize,
    request_id: Option<u64>,
) -> Result<(), SonoraError> {
    let settings = state.db.get_settings().await?;
    let enriched: Vec<PlayableTrack> = tracks
        .into_iter()
        .map(|mut t| {
            if t.cover_hash.is_none() && !t.cover_url.is_empty() {
                t.cover_hash = Some(cover_hash(&t.cover_url));
            }
            t
        })
        .collect();
    state.audio.submit(
        AudioCommand::PlayQueue {
            tracks: enriched,
            start_index,
            quality_pref: settings.quality_pref,
        },
        request_id,
        None,
    )
}

#[tauri::command]
pub fn player_jump_queue(
    state: State<'_, AppState>,
    index: usize,
    request_id: Option<u64>,
    expected: Option<(String, i64)>,
) -> Result<(), SonoraError> {
    state
        .audio
        .submit(AudioCommand::JumpQueue(index), request_id, expected)
}

#[tauri::command]
pub async fn player_reorder_queue(
    state: State<'_, AppState>,
    from_index: usize,
    to_index: usize,
) -> Result<(), SonoraError> {
    state
        .audio
        .send_command(AudioCommand::ReorderQueue {
            from_index,
            to_index,
        })
        .await
}

#[tauri::command]
pub async fn player_remove_queue_item(
    state: State<'_, AppState>,
    index: usize,
) -> Result<(), SonoraError> {
    state
        .audio
        .send_command(AudioCommand::RemoveQueueItem(index))
        .await
}

#[tauri::command]
pub async fn player_play_next(
    state: State<'_, AppState>,
    track: PlayableTrack,
) -> Result<(), SonoraError> {
    let mut t = track;
    if t.cover_hash.is_none() && !t.cover_url.is_empty() {
        t.cover_hash = Some(cover_hash(&t.cover_url));
    }
    state.audio.send_command(AudioCommand::InsertNext(t)).await
}

#[tauri::command]
pub async fn player_clear_queue(state: State<'_, AppState>) -> Result<(), SonoraError> {
    state.audio.send_command(AudioCommand::ClearQueue).await
}

#[tauri::command]
pub async fn player_toggle_pause(state: State<'_, AppState>) -> Result<(), SonoraError> {
    state.audio.send_command(AudioCommand::TogglePause).await
}

#[tauri::command]
pub async fn player_resume(state: State<'_, AppState>) -> Result<(), SonoraError> {
    state.audio.send_command(AudioCommand::Resume).await
}

#[tauri::command]
pub async fn player_next(state: State<'_, AppState>) -> Result<(), SonoraError> {
    state.audio.send_command(AudioCommand::Next).await
}

#[tauri::command]
pub async fn player_prev(state: State<'_, AppState>) -> Result<(), SonoraError> {
    state.audio.send_command(AudioCommand::Prev).await
}

#[tauri::command]
pub async fn player_retry(state: State<'_, AppState>) -> Result<(), SonoraError> {
    state.audio.send_command(AudioCommand::Retry).await
}

#[tauri::command]
pub async fn player_set_skip_on_error(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), SonoraError> {
    let prev_settings = state.db.get_settings().await?;
    let mut next_settings = prev_settings.clone();
    next_settings.skip_on_error = enabled;
    let now = now_secs();
    state.db.save_settings(&next_settings, now).await?;
    if let Err(err) = state
        .audio
        .send_command(AudioCommand::SetSkipOnError(enabled))
        .await
    {
        let _ = state.db.save_settings(&prev_settings, now).await;
        return Err(err);
    }
    Ok(())
}

#[tauri::command]
pub async fn player_practice_loop(
    state: State<'_, AppState>,
    bvid: String,
    cid: i64,
    bounds: Option<(u64, u64)>,
) -> Result<(), SonoraError> {
    if let Some((start, end)) = bounds {
        let snap = state.audio.snapshot().await;
        let track = snap
            .current_track
            .filter(|t| t.bvid == bvid && t.cid == cid)
            .ok_or_else(|| SonoraError::InvalidInput("曲目已切换".into()))?;
        let valid = |ms| {
            track.clip_segments.is_empty()
                || track
                    .clip_segments
                    .iter()
                    .any(|s| s.start_ms <= ms && ms < s.end_ms)
        };
        if end.saturating_sub(start) < 500
            || end > snap.duration_ms
            || !valid(start)
            || !valid(end - 1)
        {
            return Err(SonoraError::InvalidInput(
                "请选择有效片段内相隔至少半秒的两个时间点".into(),
            ));
        }
    }
    state
        .audio
        .send_command(AudioCommand::PracticeLoop { bvid, cid, bounds })
        .await
}

#[tauri::command]
pub async fn player_sleep_timer(
    state: State<'_, AppState>,
    minutes: Option<u32>,
) -> Result<(), SonoraError> {
    if minutes.is_some_and(|m| !(1..=1440).contains(&m)) {
        return Err(SonoraError::InvalidInput(
            "定时范围为 1 至 1440 分钟".into(),
        ));
    }
    state
        .audio
        .send_command(AudioCommand::SleepTimer(
            minutes.map(|m| std::time::Duration::from_secs(u64::from(m) * 60)),
        ))
        .await
}

#[tauri::command]
pub fn player_seek(
    state: State<'_, AppState>,
    position_ms: u64,
    request_id: Option<u64>,
    expected: Option<(String, i64)>,
) -> Result<(), SonoraError> {
    state
        .audio
        .submit(AudioCommand::Seek(position_ms), request_id, expected)
}

#[tauri::command]
pub async fn player_set_volume(state: State<'_, AppState>, volume: f32) -> Result<(), SonoraError> {
    let clamped = volume.clamp(0.0, 1.0);
    state
        .audio
        .send_command(AudioCommand::SetVolume(clamped))
        .await?;
    let mut settings = state.db.get_settings().await?;
    settings.volume = clamped;
    state.db.save_settings(&settings, now_secs()).await
}

#[tauri::command]
pub async fn player_set_mute(state: State<'_, AppState>, muted: bool) -> Result<(), SonoraError> {
    state.audio.send_command(AudioCommand::SetMute(muted)).await
}

#[tauri::command]
pub async fn player_set_mode(
    state: State<'_, AppState>,
    mode: PlayMode,
) -> Result<(), SonoraError> {
    state.audio.send_command(AudioCommand::SetMode(mode)).await
}

#[tauri::command]
pub async fn player_set_quality_pref(
    state: State<'_, AppState>,
    pref: AudioQualityPref,
) -> Result<(), SonoraError> {
    let prev_settings = state.db.get_settings().await?;
    let mut next_settings = prev_settings.clone();
    next_settings.quality_pref = pref;
    let now = now_secs();
    state.db.save_settings(&next_settings, now).await?;
    if let Err(err) = state
        .audio
        .send_command(AudioCommand::SetQualityPref(pref))
        .await
    {
        let _ = state.db.save_settings(&prev_settings, now).await;
        return Err(err);
    }
    Ok(())
}

#[tauri::command]
pub async fn player_set_eq(state: State<'_, AppState>, eq: EqSettings) -> Result<(), SonoraError> {
    state
        .audio
        .send_command(AudioCommand::SetEq(eq.clone()))
        .await?;
    let mut settings = state.db.get_settings().await?;
    settings.eq = eq;
    state.db.save_settings(&settings, now_secs()).await
}

#[tauri::command]
pub async fn player_set_loudness_norm(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), SonoraError> {
    let prev = state.db.get_settings().await?;
    let mut next = prev.clone();
    next.loudness_norm = enabled;
    let now = now_secs();
    state.db.save_settings(&next, now).await?;
    if let Err(err) = state
        .audio
        .send_command(AudioCommand::SetLoudnessNorm(enabled))
        .await
    {
        let _ = state.db.save_settings(&prev, now).await;
        return Err(err);
    }
    Ok(())
}

#[tauri::command]
pub async fn player_set_loudness_config(
    state: State<'_, AppState>,
    enabled: bool,
    target_lufs: f32,
    mode: LoudnessMode,
) -> Result<(), SonoraError> {
    let clamped_target = target_lufs.clamp(-30.0, -5.0);
    let prev = state.db.get_settings().await?;
    let mut next = prev.clone();
    next.loudness_norm = enabled;
    next.loudness_target_lufs = clamped_target;
    next.loudness_mode = mode;
    let now = now_secs();
    state.db.save_settings(&next, now).await?;
    if let Err(err) = state
        .audio
        .send_command(AudioCommand::SetLoudnessConfig {
            enabled,
            target_lufs: clamped_target,
            mode,
        })
        .await
    {
        let _ = state.db.save_settings(&prev, now).await;
        return Err(err);
    }
    Ok(())
}

#[tauri::command]
pub async fn player_list_output_devices(
    state: State<'_, AppState>,
) -> Result<Vec<AudioDeviceInfo>, SonoraError> {
    let engine = state.audio.clone();
    tokio::task::spawn_blocking(move || engine.list_output_devices())
        .await
        .map_err(|e| SonoraError::Audio(format!("无法查询音频设备：{e}")))?
}

#[tauri::command]
pub async fn player_get_device_status(
    state: State<'_, AppState>,
) -> Result<AudioDeviceStatus, SonoraError> {
    Ok(state.audio.device_status().await)
}

#[tauri::command]
pub async fn player_set_output_device(
    state: State<'_, AppState>,
    device_name: Option<String>,
) -> Result<AudioDeviceStatus, SonoraError> {
    let normalized = device_name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let prev = state.db.get_settings().await?;
    let mut next = prev.clone();
    next.output_device_name = normalized.clone();
    let now = now_secs();
    state.db.save_settings(&next, now).await?;
    if let Err(err) = state
        .audio
        .send_command(AudioCommand::SetOutputDevice(normalized))
        .await
    {
        let _ = state.db.save_settings(&prev, now).await;
        return Err(err);
    }
    // Give the worker thread a brief slice to open the selected device and update status.
    tokio::time::sleep(std::time::Duration::from_millis(60)).await;
    Ok(state.audio.device_status().await)
}

#[tauri::command]
pub async fn player_set_crossfade(
    state: State<'_, AppState>,
    secs: f32,
) -> Result<(), SonoraError> {
    let clamped = secs.clamp(0.0, 12.0);
    state
        .audio
        .send_command(AudioCommand::SetCrossfadeSecs(clamped))
        .await?;
    let mut settings = state.db.get_settings().await?;
    settings.crossfade_secs = clamped;
    state.db.save_settings(&settings, now_secs()).await
}

#[tauri::command]
pub async fn player_set_clip_bypass(
    state: State<'_, AppState>,
    bypass: bool,
    bvid: Option<String>,
    cid: Option<i64>,
) -> Result<(), SonoraError> {
    state
        .audio
        .send_command(AudioCommand::SetClipBypass {
            bypass,
            target_bvid: bvid,
            target_cid: cid,
        })
        .await
}

#[tauri::command]
pub async fn track_clip_get(
    state: State<'_, AppState>,
    bvid: String,
    cid: i64,
    exact_only: Option<bool>,
) -> Result<Option<TrackClip>, SonoraError> {
    if exact_only.unwrap_or(false) {
        state.db.get_track_clip_exact(&bvid, cid).await
    } else {
        state.db.get_track_clip(&bvid, cid).await
    }
}

#[tauri::command]
pub async fn split_album(
    state: State<'_, AppState>,
    bvid: String,
    title: String,
    cuts: Vec<sonora_store::db::studio::Cut>,
) -> Result<LocalPlaylist, SonoraError> {
    state
        .db
        .split_album(&bvid, title.trim(), cuts, now_secs())
        .await
}

#[tauri::command]
pub async fn album_marks(
    state: State<'_, AppState>,
    bvid: String,
    cid: i64,
    subtitle: bool,
) -> Result<String, SonoraError> {
    if subtitle {
        return Ok(state
            .bili
            .fetch_bili_cc_subtitle(&bvid, cid)
            .await?
            .unwrap_or_default());
    }
    state.bili.chapter_marks(&bvid, cid).await
}

#[tauri::command]
pub async fn track_clip_save(
    state: State<'_, AppState>,
    bvid: String,
    cid: i64,
    segments: Vec<TrackClipSegment>,
    max_duration_ms: Option<u64>,
) -> Result<TrackClip, SonoraError> {
    let clip = state
        .db
        .save_track_clip_clamped(&bvid, cid, &segments, max_duration_ms, now_secs())
        .await?;
    let _ = state
        .audio
        .send_command(AudioCommand::SetActiveClip {
            bvid,
            cid,
            segments: clip.segments.clone(),
            reload_effective: cid == 0,
        })
        .await;
    Ok(clip)
}

#[tauri::command]
pub async fn track_clip_delete(
    state: State<'_, AppState>,
    bvid: String,
    cid: i64,
    scope: Option<ClipScope>,
) -> Result<(), SonoraError> {
    let resolved_scope = scope.unwrap_or(if cid > 0 {
        ClipScope::Part
    } else {
        ClipScope::Default
    });
    state
        .db
        .delete_track_clip_scoped(&bvid, cid, resolved_scope)
        .await?;
    let _ = state
        .audio
        .send_command(AudioCommand::SetActiveClip {
            bvid,
            cid,
            segments: Vec::new(),
            reload_effective: true,
        })
        .await;
    Ok(())
}

#[tauri::command]
pub async fn track_clip_list_bvids(state: State<'_, AppState>) -> Result<Vec<String>, SonoraError> {
    state.db.list_clipped_bvids().await
}

#[tauri::command]
pub async fn player_get_snapshot(
    state: State<'_, AppState>,
) -> Result<PlaybackSnapshot, SonoraError> {
    Ok(state.audio.snapshot().await)
}

#[tauri::command]
pub async fn player_get_queue(state: State<'_, AppState>) -> Result<QueueSnapshot, SonoraError> {
    Ok(state.audio.queue_snapshot().await)
}

#[tauri::command]
pub async fn player_probe_quality(
    state: State<'_, AppState>,
    bvid: String,
    cid: i64,
    pref: AudioQualityPref,
) -> Result<AudioQualityInfo, SonoraError> {
    let stream = state.bili.get_playurl(&bvid, cid, pref).await?;
    if stream.quality.is_fallback {
        let _ = state.sync_tx.send(SyncEvent::QualityFallback {
            track_key: format!("{bvid}:{cid}"),
            codec_label: stream.quality.codec_label.clone(),
        });
    }
    Ok(stream.quality)
}

pub mod history;

// ---- Search / Video ----

#[tauri::command]
pub async fn search_bili(
    state: State<'_, AppState>,
    keyword: String,
    page: u32,
    scope: Option<String>,
) -> Result<SearchResultPage, SonoraError> {
    let scope_key = scope
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("default")
        .to_string();
    let (token_id, mut cancel_rx) = state.search_cancel.begin(&scope_key);

    let result = tokio::select! {
        biased;
        _ = cancel_rx.changed() => Err(SonoraError::Cancelled),
        res = state.bili.search_videos(&keyword, page.max(1)) => res,
    };
    state.search_cancel.finish(&scope_key, token_id);

    let mut res = result?;
    for track in &mut res.items {
        if !track.cover_url.is_empty() {
            track.cover_hash = Some(cover_hash(&track.cover_url));
        }
    }
    Ok(res)
}

#[tauri::command]
pub fn search_cancel(state: State<'_, AppState>, scope: Option<String>) -> Result<(), SonoraError> {
    let scope_key = scope
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("all");
    state.search_cancel.cancel(scope_key);
    Ok(())
}

#[tauri::command]
pub async fn resolve_bili_input(
    state: State<'_, AppState>,
    input: String,
) -> Result<ResolvedBiliInput, SonoraError> {
    state.bili.resolve_bili_input(&input).await
}

/// Unified video resolver shared by main search, Ctrl+K command palette, and Import modal (L02).
/// Supports BV, AV (`get_video_view_by_aid`), full URLs, share text, and `b23.tv` short links,
/// preserving 1-based `?p=N` and reporting explicit out-of-range warnings.
#[tauri::command]
pub async fn resolve_bili_video(
    state: State<'_, AppState>,
    input: String,
) -> Result<ResolvedBiliVideo, SonoraError> {
    let mut resolved = state.bili.resolve_bili_video(&input).await?;
    if !resolved.track.cover_url.is_empty() {
        match state
            .artwork
            .fetch_or_get_cover(&resolved.track.cover_url, CoverSize::Thumb256)
            .await
        {
            Ok((hash, _, palette)) => {
                resolved.track.cover_hash = Some(hash);
                if palette.is_some() {
                    resolved.track.palette = palette;
                }
            }
            Err(e) => warn!("failed to cache cover for {}: {e}", resolved.track.bvid),
        }
    }
    state.db.upsert_track(&resolved.track).await?;
    state
        .db
        .replace_track_parts(&resolved.track.bvid, &resolved.parts)
        .await?;
    Ok(resolved)
}

#[tauri::command]
pub async fn video_get_parts(
    state: State<'_, AppState>,
    bvid: String,
) -> Result<VideoPartsResponse, SonoraError> {
    let (mut track, parts) = state.bili.get_video_view(&bvid).await?;
    if !track.cover_url.is_empty() {
        match state
            .artwork
            .fetch_or_get_cover(&track.cover_url, CoverSize::Thumb256)
            .await
        {
            Ok((hash, _, palette)) => {
                track.cover_hash = Some(hash);
                if palette.is_some() {
                    track.palette = palette;
                }
            }
            Err(e) => warn!("failed to cache cover for {bvid}: {e}"),
        }
    }
    state.db.upsert_track(&track).await?;
    state.db.replace_track_parts(&track.bvid, &parts).await?;
    Ok(VideoPartsResponse { track, parts })
}

// ---- Lyrics ----

#[tauri::command]
pub async fn lyrics_get(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    bvid: String,
    cid: i64,
    title: String,
    owner_name: String,
    force_refresh: Option<bool>,
) -> Result<LyricsEntry, SonoraError> {
    let track_key = format!("{bvid}:{cid}");
    let force = force_refresh.unwrap_or(false);
    let existing = state.db.get_lyrics(&track_key).await?;

    if let Some(cached) = existing.clone() {
        // Always protect existing local/non-empty lyrics on normal load, and NEVER overwrite local on auto refresh.
        if (!force && (cached.source != "none" || !cached.content.is_empty()))
            || cached.source == "local"
        {
            return Ok(cached);
        }
    }

    let now = now_secs();
    if bvid.starts_with("local_") && !force {
        return Ok(LyricsEntry {
            track_key,
            source: "none".into(),
            format: "plain".into(),
            content: String::new(),
            offset_ms: 0,
            updated_at: now,
        });
    }
    let (title, artist) = clean_music_title(&title, &owner_name);
    let duration = state
        .audio
        .snapshot()
        .await
        .current_track
        .filter(|t| t.bvid == bvid && t.cid == cid)
        .map_or(0, |t| t.duration_sec);
    let candidates = lyrics::search(
        &state,
        lyrics::Query {
            title: &title,
            artist: &artist,
            video: Some((&bvid, cid)),
            duration,
        },
        &format!("auto:{}", window.label()),
    )
    .await?;
    if let Some(best) = candidates.into_iter().next() {
        let synced = best.synced_lyrics.filter(|s| !s.trim().is_empty());
        let format = if synced.is_some() { "lrc" } else { "plain" };
        if let Some(content) = synced.or(best.plain_lyrics) {
            let entry = LyricsEntry {
                track_key,
                source: best.source,
                format: format.into(),
                content,
                offset_ms: 0,
                updated_at: now,
            };
            let saved = state.db.upsert_online_lyrics_safe(&entry).await?;
            notify_lyrics(&state, &saved.track_key);
            return Ok(saved);
        }
    }

    // Never wipe existing non-empty lyrics on offline/empty result!
    if let Some(prev) = existing {
        if prev.source != "none" && !prev.content.trim().is_empty() {
            return Ok(prev);
        }
    }

    let empty = LyricsEntry {
        track_key,
        source: "none".into(),
        format: "plain".into(),
        content: String::new(),
        offset_ms: 0,
        updated_at: now,
    };
    state.db.upsert_online_lyrics_safe(&empty).await
}

/// Fetches fresh CC subtitles + online candidates WITHOUT writing to SQLite so the user
/// can preview and decide whether to adopt them (P02).
#[tauri::command]
pub async fn lyrics_preview_refresh(
    state: State<'_, AppState>,
    bvid: String,
    cid: i64,
    title: String,
    owner_name: String,
) -> Result<Vec<LyricsCandidate>, SonoraError> {
    let duration = state
        .audio
        .snapshot()
        .await
        .current_track
        .filter(|t| t.bvid == bvid && t.cid == cid)
        .map_or(0, |t| t.duration_sec);
    let (title, artist) = clean_music_title(&title, &owner_name);
    lyrics::search(
        &state,
        lyrics::Query {
            title: &title,
            artist: &artist,
            video: Some((&bvid, cid)),
            duration,
        },
        "lyrics",
    )
    .await
}

#[tauri::command]
pub async fn lyrics_search_candidates(
    state: State<'_, AppState>,
    query: String,
    artist: Option<String>,
) -> Result<Vec<LyricsCandidate>, SonoraError> {
    let duration = state.audio.snapshot().await.duration_ms as i64 / 1000;
    lyrics::search(
        &state,
        lyrics::Query {
            title: &query,
            artist: artist.as_deref().unwrap_or(""),
            video: None,
            duration,
        },
        "lyrics",
    )
    .await
}

#[tauri::command]
pub async fn lyrics_select_candidate(
    state: State<'_, AppState>,
    track_key: String,
    candidate: LyricsCandidate,
) -> Result<LyricsEntry, SonoraError> {
    if state
        .db
        .get_settings()
        .await?
        .lyric_locks
        .get(&track_key)
        .is_some_and(|s| s != &candidate.source)
    {
        return Err(SonoraError::InvalidInput("请先解锁当前歌词来源".into()));
    }
    let format = if candidate.synced_lyrics.is_some() {
        "lrc"
    } else {
        "plain"
    };
    let content = candidate
        .synced_lyrics
        .or(candidate.plain_lyrics)
        .unwrap_or_default();
    if content.trim().is_empty() {
        return Err(SonoraError::InvalidInput(
            "候选歌词内容为空，未替换当前歌词".into(),
        ));
    }
    let entry = LyricsEntry {
        track_key,
        source: candidate.source,
        format: format.into(),
        content,
        offset_ms: 0,
        updated_at: now_secs(),
    };
    let saved = state
        .db
        .apply_selected_lyrics(&entry, "采用候选歌词")
        .await?;
    notify_lyrics(&state, &saved.track_key);
    Ok(saved)
}

fn notify_lyrics(state: &AppState, key: &str) {
    let _ = state.sync_tx.send(SyncEvent::LyricsChanged {
        track_key: key.into(),
    });
}

#[tauri::command]
pub async fn lyrics_set_offset(
    state: State<'_, AppState>,
    track_key: String,
    offset_ms: i64,
) -> Result<(), SonoraError> {
    state
        .db
        .set_lyrics_offset(&track_key, offset_ms, now_secs())
        .await?;
    notify_lyrics(&state, &track_key);
    Ok(())
}

#[tauri::command]
pub async fn lyrics_import_lrc(
    state: State<'_, AppState>,
    track_key: String,
    content: String,
    note: Option<String>,
) -> Result<LyricsEntry, SonoraError> {
    if content.contains('\0') {
        return Err(SonoraError::InvalidInput(
            "检测到二进制字符，文件可能不是有效的纯文本或 LRC 歌词".into(),
        ));
    }
    let normalized = content.trim_start_matches('\u{feff}').to_string();
    let has_timestamps = normalized.contains('[')
        && normalized.lines().any(|line| {
            let t = line.trim_start();
            t.starts_with('[') && t.chars().nth(1).is_some_and(|c| c.is_ascii_digit())
        });
    let format = if has_timestamps { "lrc" } else { "plain" };
    let rev_note = note.unwrap_or_else(|| "手动编辑 / 导入".into());
    let saved = state
        .db
        .save_user_lyrics(&track_key, format, &normalized, None, &rev_note, now_secs())
        .await?;
    notify_lyrics(&state, &track_key);
    Ok(saved)
}

#[tauri::command]
pub async fn lyrics_list_revisions(
    state: State<'_, AppState>,
    track_key: String,
) -> Result<Vec<LyricsRevision>, SonoraError> {
    state.db.list_lyrics_revisions(&track_key).await
}

#[tauri::command]
pub async fn lyrics_restore_revision(
    state: State<'_, AppState>,
    track_key: String,
    revision_id: i64,
) -> Result<LyricsEntry, SonoraError> {
    let saved = state
        .db
        .restore_lyrics_revision(&track_key, revision_id, now_secs())
        .await?;
    notify_lyrics(&state, &track_key);
    Ok(saved)
}

// ---- Settings / Cache / Visibility ----

#[tauri::command]
pub async fn settings_get_all(state: State<'_, AppState>) -> Result<AppSettings, SonoraError> {
    state.db.get_settings().await
}

#[tauri::command]
pub async fn settings_update(
    state: State<'_, AppState>,
    settings: AppSettings,
) -> Result<(), SonoraError> {
    let _ = state
        .audio
        .send_command(AudioCommand::SetQualityPref(settings.quality_pref))
        .await;
    let _ = state
        .audio
        .send_command(AudioCommand::SetVolume(settings.volume))
        .await;
    let _ = state
        .audio
        .send_command(AudioCommand::SetEq(settings.eq.clone()))
        .await;
    let _ = state
        .audio
        .send_command(AudioCommand::SetLoudnessConfig {
            enabled: settings.loudness_norm,
            target_lufs: settings.loudness_target_lufs,
            mode: settings.loudness_mode,
        })
        .await;
    let _ = state
        .audio
        .send_command(AudioCommand::SetOutputDevice(
            settings.output_device_name.clone(),
        ))
        .await;
    let _ = state
        .audio
        .send_command(AudioCommand::SetCrossfadeSecs(settings.crossfade_secs))
        .await;
    let _ = state
        .audio
        .send_command(AudioCommand::SetSkipOnError(settings.skip_on_error))
        .await;
    state.db.save_settings(&settings, now_secs()).await?;
    let _ = state
        .cache
        .evict_covers_lru(settings.cover_cache_limit_bytes);
    let _ = state
        .db
        .reconcile_audio_cache(
            state.cache.audio_dir(),
            settings.audio_cache_limit_bytes,
            &state.audio.protected_cache_keys()?,
        )
        .await;
    Ok(())
}

#[tauri::command]
pub async fn cache_get_stats(state: State<'_, AppState>) -> Result<CacheStats, SonoraError> {
    let cache = state.cache.clone();
    tokio::task::spawn_blocking(move || cache.get_stats())
        .await
        .map_err(|e| SonoraError::Cache(e.to_string()))?
}

#[tauri::command]
pub async fn cache_clear(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    covers: bool,
    audio: bool,
) -> Result<CacheStats, SonoraError> {
    require_main(&window)?;
    let cache = state.cache.clone();
    let engine = state.audio.clone();
    let (stats, mut protected) = tokio::task::spawn_blocking(move || {
        if covers {
            cache.clear_covers()?;
        }
        let protected = engine.protected_cache_keys()?;
        if audio {
            cache.clear_audio_except(&protected)?;
        }
        Ok::<_, SonoraError>((cache.get_stats()?, protected))
    })
    .await
    .map_err(|e| SonoraError::Cache(e.to_string()))??;
    if audio {
        protected.extend(state.audio.protected_cache_keys()?);
        state.db.clear_audio_cache_except(&protected).await?;
    }
    Ok(stats)
}

#[tauri::command]
pub async fn ui_set_visibility(
    state: State<'_, AppState>,
    visible: bool,
) -> Result<(), SonoraError> {
    state.audio.set_ui_visible(visible);
    if !visible {
        let perf = state.perf.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(350)).await;
            let _ = tokio::task::spawn_blocking(move || perf.trim_idle_webview_memory()).await;
        });
    }
    Ok(())
}

// ---- Window helpers & Performance Monitor ----

#[tauri::command]
pub fn window_show_main(app: AppHandle) {
    if let Some(tray_win) = app.get_webview_window("tray-menu") {
        let _ = tray_win.hide();
    }
    if let Some(main_win) = app.get_webview_window("main") {
        let _ = main_win.show();
        let _ = main_win.unminimize();
        let _ = main_win.set_focus();
        app.state::<AppState>().audio.set_ui_visible(true);
    }
}

#[tauri::command]
pub fn window_hide_tray_menu(app: AppHandle) {
    if let Some(tray_win) = app.get_webview_window("tray-menu") {
        let _ = tray_win.hide();
    }
}

#[tauri::command]
pub async fn app_quit(app: AppHandle) {
    let state = app.state::<AppState>();
    let db = state.db.clone();
    let audio = state.audio.clone();
    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        crate::persist_playback_session(&db, &audio),
    )
    .await;
    app.exit(0);
}

#[tauri::command]
pub async fn perf_get_metrics(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> Result<PerfMetrics, SonoraError> {
    if !window.is_visible().unwrap_or(false) || window.is_minimized().unwrap_or(true) {
        return Err(SonoraError::Cancelled);
    }
    Ok(state.perf.sample(&state.audio, &state.cache).await)
}

#[tauri::command]
pub async fn perf_monitor_enabled(state: State<'_, AppState>) -> Result<bool, SonoraError> {
    Ok(state.db.get_settings().await?.perf_monitor_enabled)
}

#[tauri::command]
pub async fn perf_monitor_set_open(
    app: AppHandle,
    state: State<'_, AppState>,
    open: bool,
) -> Result<(), SonoraError> {
    if open {
        if let Some(win) = app.get_webview_window("perf-monitor") {
            let _ = win.show();
            let _ = win.set_focus();
        } else {
            let _win = WebviewWindowBuilder::new(
                &app,
                "perf-monitor",
                WebviewUrl::App("index.html#perf".into()),
            )
            .title("Sonora 性能监控")
            .inner_size(336.0, 296.0)
            .min_inner_size(260.0, 224.0)
            .decorations(false)
            .transparent(true)
            .background_color(Color(0, 0, 0, 0))
            .shadow(false)
            .always_on_top(true)
            .resizable(true)
            .center()
            .build()
            .map_err(|e| SonoraError::Internal(format!("failed to create perf window: {e}")))?;
        }
    } else if let Some(win) = app.get_webview_window("perf-monitor") {
        let _ = win.hide();
    }

    let mut settings = state.db.get_settings().await?;
    settings.perf_monitor_enabled = open;
    state.db.save_settings(&settings, now_secs()).await?;
    Ok(())
}

// ---- Theme Studio & Community Theme Plugins ----

#[tauri::command]
pub async fn theme_list_installed(
    state: State<'_, AppState>,
) -> Result<Vec<ThemeManifest>, SonoraError> {
    state.themes.list_all_themes(&state.db).await
}

#[tauri::command]
pub async fn theme_get_active(state: State<'_, AppState>) -> Result<ThemeManifest, SonoraError> {
    state.themes.get_active_theme(&state.db).await
}

#[tauri::command]
pub async fn theme_apply(
    state: State<'_, AppState>,
    id: String,
) -> Result<ThemeManifest, SonoraError> {
    let theme = state
        .themes
        .find_theme(&state.db, &id)
        .await?
        .ok_or_else(|| SonoraError::NotFound(format!("未找到主题: {id}")))?;
    let mut settings = state.db.get_settings().await?;
    settings.active_theme_id = theme.id.clone();
    state.db.save_settings(&settings, now_secs()).await?;
    let _ = state.sync_tx.send(SyncEvent::ThemeChanged {
        theme: theme.clone(),
    });
    Ok(theme)
}

#[tauri::command]
pub async fn theme_save_custom(
    state: State<'_, AppState>,
    mut manifest: ThemeManifest,
    apply_immediately: Option<bool>,
) -> Result<ThemeManifest, SonoraError> {
    let builtin_ids: std::collections::HashSet<String> =
        builtin_themes().into_iter().map(|t| t.id).collect();
    manifest.is_builtin = false;
    let mut normalized = validate_and_normalize_manifest(manifest)?;
    if builtin_ids.contains(&normalized.id) {
        normalized.id = format!("{}-custom", normalized.id);
    }
    let now = now_secs();
    state.db.upsert_installed_theme(&normalized, now).await?;
    let _ = state.themes.save_local_theme_file(&normalized);

    if apply_immediately.unwrap_or(true) {
        let mut settings = state.db.get_settings().await?;
        settings.active_theme_id = normalized.id.clone();
        state.db.save_settings(&settings, now).await?;
        let _ = state.sync_tx.send(SyncEvent::ThemeChanged {
            theme: normalized.clone(),
        });
    }
    Ok(normalized)
}

#[tauri::command]
pub async fn theme_delete(
    state: State<'_, AppState>,
    id: String,
) -> Result<ThemeManifest, SonoraError> {
    if builtin_themes().iter().any(|t| t.id == id) {
        return Err(SonoraError::InvalidInput("内置主题不可删除".into()));
    }
    state.db.delete_installed_theme(&id).await?;
    state.themes.remove_local_theme_file(&id);

    let mut settings = state.db.get_settings().await?;
    if settings.active_theme_id == id {
        let fallback = builtin_default_theme();
        settings.active_theme_id = fallback.id.clone();
        state.db.save_settings(&settings, now_secs()).await?;
        let _ = state.sync_tx.send(SyncEvent::ThemeChanged {
            theme: fallback.clone(),
        });
        return Ok(fallback);
    }
    state.themes.get_active_theme(&state.db).await
}

#[tauri::command]
pub async fn theme_export_json(
    state: State<'_, AppState>,
    id: String,
) -> Result<String, SonoraError> {
    let mut theme = state
        .themes
        .find_theme(&state.db, &id)
        .await?
        .ok_or_else(|| SonoraError::NotFound(format!("未找到主题: {id}")))?;
    theme.is_builtin = false;
    serde_json::to_string_pretty(&theme)
        .map_err(|e| SonoraError::Internal(format!("主题导出序列化失败: {e}")))
}

#[tauri::command]
pub async fn theme_import_json(
    state: State<'_, AppState>,
    json: String,
    apply_immediately: Option<bool>,
) -> Result<ThemeManifest, SonoraError> {
    let mut manifest: ThemeManifest = serde_json::from_str(&json)
        .map_err(|e| SonoraError::InvalidInput(format!("主题 JSON 格式有误: {e}")))?;
    let builtin_ids: std::collections::HashSet<String> =
        builtin_themes().into_iter().map(|t| t.id).collect();
    manifest.is_builtin = false;
    let mut normalized = validate_and_normalize_manifest(manifest)?;
    if builtin_ids.contains(&normalized.id) {
        normalized.id = format!("{}-imported", normalized.id);
    }
    let now = now_secs();
    state.db.upsert_installed_theme(&normalized, now).await?;
    let _ = state.themes.save_local_theme_file(&normalized);

    if apply_immediately.unwrap_or(true) {
        let mut settings = state.db.get_settings().await?;
        settings.active_theme_id = normalized.id.clone();
        state.db.save_settings(&settings, now).await?;
        let _ = state.sync_tx.send(SyncEvent::ThemeChanged {
            theme: normalized.clone(),
        });
    }
    Ok(normalized)
}

#[tauri::command]
pub fn theme_open_folder(state: State<'_, AppState>) -> Result<String, SonoraError> {
    state.themes.open_themes_folder()
}

#[tauri::command]
pub async fn theme_sources_list(
    state: State<'_, AppState>,
) -> Result<Vec<ThemePluginSource>, SonoraError> {
    state.db.list_theme_sources().await
}

#[tauri::command]
pub async fn theme_source_add(
    state: State<'_, AppState>,
    name: String,
    url: String,
) -> Result<ThemePluginSource, SonoraError> {
    let trimmed_url = url.trim().to_string();
    let _ = crate::themes::expand_source_urls(&trimmed_url)?;
    let clean_name = {
        let n = name.trim();
        if n.is_empty() {
            trimmed_url.clone()
        } else {
            n.to_string()
        }
    };
    let mut id = sanitize_theme_id(&clean_name);
    if id.is_empty() {
        id = format!("src-{}", now_secs());
    }
    if id == sonora_store::OFFICIAL_THEME_SOURCE_ID {
        id = format!("{id}-custom");
    }
    let source = ThemePluginSource {
        id,
        name: clean_name,
        url: trimmed_url,
        enabled: true,
        is_official: false,
        updated_at: now_secs(),
    };
    state.db.upsert_theme_source(&source).await?;
    Ok(source)
}

#[tauri::command]
pub async fn theme_source_toggle(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> Result<(), SonoraError> {
    state
        .db
        .set_theme_source_enabled(&id, enabled, now_secs())
        .await
}

#[tauri::command]
pub async fn theme_source_remove(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), SonoraError> {
    state.db.delete_theme_source(&id).await
}

#[tauri::command]
pub async fn theme_catalog_fetch(
    state: State<'_, AppState>,
) -> Result<ThemeCatalogResult, SonoraError> {
    state.themes.fetch_catalog(&state.db).await
}

#[tauri::command]
pub async fn theme_rollback(
    state: State<'_, AppState>,
    id: String,
) -> Result<ThemeManifest, SonoraError> {
    let theme = state.themes.rollback(&state.db, &id, now_secs()).await?;
    if state.db.get_settings().await?.active_theme_id == id {
        let _ = state.sync_tx.send(SyncEvent::ThemeChanged {
            theme: theme.clone(),
        });
    }
    Ok(theme)
}

#[tauri::command]
pub async fn theme_install_from_url(
    source_id: String,
    state: State<'_, AppState>,
    url: String,
    apply_immediately: Option<bool>,
) -> Result<ThemeManifest, SonoraError> {
    let now = now_secs();
    let theme = state
        .themes
        .install_from_url(&state.db, &url, &source_id, now)
        .await?;
    if apply_immediately.unwrap_or(true) {
        let mut settings = state.db.get_settings().await?;
        settings.active_theme_id = theme.id.clone();
        state.db.save_settings(&settings, now).await?;
        let _ = state.sync_tx.send(SyncEvent::ThemeChanged {
            theme: theme.clone(),
        });
    }
    Ok(theme)
}

// ---- App Auto-Update Check (U01) ----

#[tauri::command]
pub async fn update_get_status(
    state: State<'_, AppState>,
) -> Result<UpdateStatusSnapshot, SonoraError> {
    Ok(state.updates.get_status())
}

#[tauri::command]
pub async fn update_set_enabled(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<UpdateStatusSnapshot, SonoraError> {
    state.updates.set_enabled(enabled).await
}

#[tauri::command]
pub async fn update_check_now(
    state: State<'_, AppState>,
) -> Result<UpdateStatusSnapshot, SonoraError> {
    Ok(state.updates.check_now().await)
}

#[tauri::command]
pub async fn update_dismiss_prompt(
    state: State<'_, AppState>,
) -> Result<UpdateStatusSnapshot, SonoraError> {
    state.updates.dismiss_prompt().await
}

#[tauri::command]
pub fn update_open_release_page() -> Result<String, SonoraError> {
    crate::updates::UpdateService::open_release_page()
}
