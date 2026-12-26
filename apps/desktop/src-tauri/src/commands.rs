use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sonora_audio::AudioCommand;
use sonora_bili::{clean_music_title, BiliCredentials, QrPollOutcome};
use sonora_shared::{
    builtin_default_theme, builtin_themes, sanitize_theme_id, validate_and_normalize_manifest,
    AccountInfo, AppSettings, AudioQualityInfo, AudioQualityPref, CacheStats, EqSettings,
    FavFolder, FolderKind, FolderPreviewPage, FolderTrackItem, ImportPlaylistItem, LocalPlaylist,
    LocalPlaylistItem, LocalPlaylistTrackView, LyricsCandidate, LyricsEntry, PerfMetrics,
    PlayHistoryEntry, PlayMode, PlayableTrack, PlaybackSnapshot, QrPollStatus, QrSession,
    QueueSnapshot, ResolvedBiliInput, SearchResultPage, SonoraError, SyncEvent,
    ThemeCatalogResult, ThemeManifest, ThemePluginSource, Track, TrackClip, TrackClipSegment,
    TrackPart,
};
use sonora_store::{cover_hash, CoverSize, StoredCredentials, DEFAULT_LIBRARY_ID};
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

fn to_stored(c: &BiliCredentials) -> StoredCredentials {
    StoredCredentials {
        sessdata: c.sessdata.clone(),
        bili_jct: c.bili_jct.clone(),
        dede_user_id: c.dede_user_id.clone(),
        dede_user_id_ck_md5: c.dede_user_id_ck_md5.clone(),
        refresh_token: c.refresh_token.clone(),
    }
}

#[tauri::command]
pub fn ping() -> PingResponse {
    PingResponse {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
        engine: "sonora-rust",
    }
}

// ---- Auth ----

#[tauri::command]
pub async fn auth_qr_generate(state: State<'_, AppState>) -> Result<QrSession, SonoraError> {
    state.bili.generate_qr().await
}

#[tauri::command]
pub async fn auth_qr_poll(
    state: State<'_, AppState>,
    qrcode_key: String,
) -> Result<QrPollStatus, SonoraError> {
    match state.bili.poll_qr(&qrcode_key).await? {
        QrPollOutcome::Waiting => Ok(QrPollStatus::Waiting),
        QrPollOutcome::Scanned => Ok(QrPollStatus::Scanned),
        QrPollOutcome::Expired => Ok(QrPollStatus::Expired),
        QrPollOutcome::Success {
            mut account,
            credentials,
        } => {
            state.keychain.save(&to_stored(&credentials))?;
            if !account.face_url.is_empty() {
                if let Ok((hash, _, _)) = state
                    .artwork
                    .fetch_or_get_cover(&account.face_url, CoverSize::Thumb256)
                    .await
                {
                    account.face_hash = Some(hash);
                }
            }
            state.db.upsert_account(&account).await?;
            let _ = state.sync_tx.send(SyncEvent::AccountUpdated {
                is_logged_in: true,
                is_vip: account.vip.is_vip(),
            });
            Ok(QrPollStatus::Success { account })
        }
    }
}

#[tauri::command]
pub async fn auth_get_account(
    state: State<'_, AppState>,
) -> Result<Option<AccountInfo>, SonoraError> {
    state.db.get_latest_account().await
}

#[tauri::command]
pub async fn auth_logout(state: State<'_, AppState>) -> Result<(), SonoraError> {
    state.keychain.clear()?;
    state.bili.set_credentials(None).await;
    state.db.clear_accounts().await?;
    let _ = state.sync_tx.send(SyncEvent::AccountUpdated {
        is_logged_in: false,
        is_vip: false,
    });
    Ok(())
}

// ---- Favorite folders ----

/// Fetches the user's Bilibili folders on demand for the Import modal without polluting the music sidebar.
#[tauri::command]
pub async fn fav_fetch_remote_folders(
    state: State<'_, AppState>,
) -> Result<Vec<FavFolder>, SonoraError> {
    let account = state
        .db
        .get_latest_account()
        .await?
        .ok_or(SonoraError::AuthRequired)?;

    let mut folders = state.bili.list_created_folders(account.mid).await?;
    let mut page = 1u32;
    loop {
        match state.bili.list_collected_folders(account.mid, page).await {
            Ok((batch, has_more)) => {
                folders.extend(batch);
                if !has_more || page >= 10 {
                    break;
                }
                page += 1;
            }
            Err(e) => {
                warn!("failed to fetch collected folders page {page}: {e}");
                break;
            }
        }
    }

    for folder in &mut folders {
        if let Some(ref url) = folder.cover_url {
            folder.cover_hash = Some(cover_hash(url));
        }
    }
    Ok(folders)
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
    state.db.list_fav_folders().await
}

#[tauri::command]
pub async fn fav_sync_now(state: State<'_, AppState>) -> Result<Vec<FavFolder>, SonoraError> {
    let account = state
        .db
        .get_latest_account()
        .await?
        .ok_or(SonoraError::AuthRequired)?;

    let mut folders = state.bili.list_created_folders(account.mid).await?;
    let mut page = 1u32;
    loop {
        let (batch, has_more) = state.bili.list_collected_folders(account.mid, page).await?;
        folders.extend(batch);
        if !has_more || page >= 10 {
            break;
        }
        page += 1;
    }

    for folder in &mut folders {
        if let Some(ref url) = folder.cover_url {
            folder.cover_hash = Some(cover_hash(url));
        }
    }

    state.db.replace_fav_folders(account.mid, &folders).await?;
    let _ = state.sync_tx.send(SyncEvent::FoldersSynced {
        count: folders.len(),
    });
    state.db.list_fav_folders().await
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
    let id = format!("pl_{}_{}", now, (SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().subsec_nanos()));
    state.db.create_local_playlist(&id, &title, &description, now).await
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
    let existing = state.db.get_local_playlist_items(&playlist_id).await?;
    let start_pos = existing.len() as i64;
    let now = now_secs();
    let normalized: Vec<LocalPlaylistItem> = items
        .into_iter()
        .enumerate()
        .map(|(i, mut item)| {
            item.playlist_id = playlist_id.clone();
            item.position = start_pos + i as i64;
            item.added_at = now;
            item
        })
        .collect();
    state.db.add_local_playlist_items(&playlist_id, &normalized).await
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
    state.db.rename_local_playlist(&id, &title, now_secs()).await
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
pub async fn playlist_import_items(
    state: State<'_, AppState>,
    playlist_id: Option<String>,
    new_title: Option<String>,
    items: Vec<ImportPlaylistItem>,
    also_add_to_default: Option<bool>,
) -> Result<LocalPlaylist, SonoraError> {
    if items.is_empty() {
        return Err(SonoraError::InvalidInput("no tracks selected to import".into()));
    }

    let now = now_secs();
    let default_lib = state.db.ensure_default_library(now).await?;
    let mut tracks_to_upsert: Vec<Track> = Vec::with_capacity(items.len());
    for it in &items {
        let mut t = it.track.clone();
        if t.cover_hash.is_none() && !t.cover_url.is_empty() {
            t.cover_hash = Some(cover_hash(&t.cover_url));
        }
        tracks_to_upsert.push(t);
    }
    state.db.upsert_tracks_batch(&tracks_to_upsert).await?;

    let target_playlist = match playlist_id {
        Some(id) if !id.trim().is_empty() => {
            let list = state.db.list_local_playlists().await?;
            list.into_iter()
                .find(|p| p.id == id)
                .ok_or_else(|| SonoraError::NotFound("target playlist not found".into()))?
        }
        _ => match new_title.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            Some(title) => {
                let id = format!(
                    "pl_{}_{}",
                    now,
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .subsec_nanos()
                );
                state.db.create_local_playlist(&id, &title, "", now).await?
            }
            None => default_lib.clone(),
        },
    };

    let append_dedup = |target_id: String, src: &[ImportPlaylistItem], existing: Vec<LocalPlaylistTrackView>| {
        let mut seen: std::collections::HashSet<(String, i64)> = existing
            .iter()
            .map(|e| (e.track.bvid.clone(), e.cid))
            .collect();
        let mut next_pos = existing.len() as i64;
        let mut new_rows: Vec<LocalPlaylistItem> = Vec::new();
        for it in src {
            let key = (it.track.bvid.clone(), it.cid);
            if seen.insert(key) {
                new_rows.push(LocalPlaylistItem {
                    playlist_id: target_id.clone(),
                    bvid: it.track.bvid.clone(),
                    cid: it.cid,
                    custom_title: it.custom_title.clone().or_else(|| Some(it.track.title.clone())),
                    position: next_pos,
                    added_at: now,
                });
                next_pos += 1;
            }
        }
        new_rows
    };

    let existing = state.db.get_local_playlist_items(&target_playlist.id).await?;
    let new_rows = append_dedup(target_playlist.id.clone(), &items, existing);
    if !new_rows.is_empty() {
        state
            .db
            .add_local_playlist_items(&target_playlist.id, &new_rows)
            .await?;
    }

    if target_playlist.id != DEFAULT_LIBRARY_ID && also_add_to_default.unwrap_or(true) {
        let def_existing = state.db.get_local_playlist_items(DEFAULT_LIBRARY_ID).await?;
        let def_rows = append_dedup(DEFAULT_LIBRARY_ID.to_string(), &items, def_existing);
        if !def_rows.is_empty() {
            state
                .db
                .add_local_playlist_items(DEFAULT_LIBRARY_ID, &def_rows)
                .await?;
        }
    }

    let updated = state
        .db
        .list_local_playlists()
        .await?
        .into_iter()
        .find(|p| p.id == target_playlist.id)
        .unwrap_or(target_playlist);
    Ok(updated)
}

// ---- Playback engine commands ----

#[tauri::command]
pub async fn player_play_track(
    state: State<'_, AppState>,
    track: PlayableTrack,
    start_ms: Option<u64>,
) -> Result<(), SonoraError> {
    let settings = state.db.get_settings().await?;
    let mut t = track;
    if t.cover_hash.is_none() && !t.cover_url.is_empty() {
        t.cover_hash = Some(cover_hash(&t.cover_url));
    }
    state
        .audio
        .send_command(AudioCommand::LoadAndPlay {
            track: t,
            start_ms: start_ms.unwrap_or(0),
            quality_pref: settings.quality_pref,
        })
        .await
}

#[tauri::command]
pub async fn player_play_queue(
    state: State<'_, AppState>,
    tracks: Vec<PlayableTrack>,
    start_index: usize,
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
    state
        .audio
        .send_command(AudioCommand::PlayQueue {
            tracks: enriched,
            start_index,
            quality_pref: settings.quality_pref,
        })
        .await
}

#[tauri::command]
pub async fn player_jump_queue(
    state: State<'_, AppState>,
    index: usize,
) -> Result<(), SonoraError> {
    state.audio.send_command(AudioCommand::JumpQueue(index)).await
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
pub async fn player_seek(state: State<'_, AppState>, position_ms: u64) -> Result<(), SonoraError> {
    state.audio.send_command(AudioCommand::Seek(position_ms)).await
}

#[tauri::command]
pub async fn player_set_volume(state: State<'_, AppState>, volume: f32) -> Result<(), SonoraError> {
    let clamped = volume.clamp(0.0, 1.0);
    state.audio.send_command(AudioCommand::SetVolume(clamped)).await?;
    let mut settings = state.db.get_settings().await?;
    settings.volume = clamped;
    state.db.save_settings(&settings, now_secs()).await
}

#[tauri::command]
pub async fn player_set_mute(state: State<'_, AppState>, muted: bool) -> Result<(), SonoraError> {
    state.audio.send_command(AudioCommand::SetMute(muted)).await
}

#[tauri::command]
pub async fn player_set_mode(state: State<'_, AppState>, mode: PlayMode) -> Result<(), SonoraError> {
    state.audio.send_command(AudioCommand::SetMode(mode)).await
}

#[tauri::command]
pub async fn player_set_quality_pref(
    state: State<'_, AppState>,
    pref: AudioQualityPref,
) -> Result<(), SonoraError> {
    state.audio.send_command(AudioCommand::SetQualityPref(pref)).await?;
    let mut settings = state.db.get_settings().await?;
    settings.quality_pref = pref;
    state.db.save_settings(&settings, now_secs()).await
}

#[tauri::command]
pub async fn player_set_eq(
    state: State<'_, AppState>,
    eq: EqSettings,
) -> Result<(), SonoraError> {
    state.audio.send_command(AudioCommand::SetEq(eq.clone())).await?;
    let mut settings = state.db.get_settings().await?;
    settings.eq = eq;
    state.db.save_settings(&settings, now_secs()).await
}

#[tauri::command]
pub async fn player_set_loudness_norm(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), SonoraError> {
    state.audio.send_command(AudioCommand::SetLoudnessNorm(enabled)).await?;
    let mut settings = state.db.get_settings().await?;
    settings.loudness_norm = enabled;
    state.db.save_settings(&settings, now_secs()).await
}

#[tauri::command]
pub async fn player_set_crossfade(
    state: State<'_, AppState>,
    secs: f32,
) -> Result<(), SonoraError> {
    let clamped = secs.clamp(0.0, 12.0);
    state.audio.send_command(AudioCommand::SetCrossfadeSecs(clamped)).await?;
    let mut settings = state.db.get_settings().await?;
    settings.crossfade_secs = clamped;
    state.db.save_settings(&settings, now_secs()).await
}

#[tauri::command]
pub async fn player_set_clip_bypass(
    state: State<'_, AppState>,
    bypass: bool,
) -> Result<(), SonoraError> {
    state.audio.send_command(AudioCommand::SetClipBypass(bypass)).await
}

#[tauri::command]
pub async fn track_clip_get(
    state: State<'_, AppState>,
    bvid: String,
    cid: i64,
) -> Result<Option<TrackClip>, SonoraError> {
    state.db.get_track_clip(&bvid, cid).await
}

#[tauri::command]
pub async fn track_clip_save(
    state: State<'_, AppState>,
    bvid: String,
    cid: i64,
    segments: Vec<TrackClipSegment>,
) -> Result<TrackClip, SonoraError> {
    let clip = state
        .db
        .save_track_clip(&bvid, cid, &segments, now_secs())
        .await?;
    let _ = state
        .audio
        .send_command(AudioCommand::SetActiveClip {
            bvid,
            cid,
            segments: clip.segments.clone(),
        })
        .await;
    Ok(clip)
}

#[tauri::command]
pub async fn track_clip_delete(
    state: State<'_, AppState>,
    bvid: String,
    cid: i64,
) -> Result<(), SonoraError> {
    state.db.delete_track_clip(&bvid, cid).await?;
    let _ = state
        .audio
        .send_command(AudioCommand::SetActiveClip {
            bvid,
            cid,
            segments: Vec::new(),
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

#[tauri::command]
pub async fn play_history_list(
    state: State<'_, AppState>,
    limit: Option<i64>,
) -> Result<Vec<PlayHistoryEntry>, SonoraError> {
    state.db.list_play_history(limit.unwrap_or(50)).await
}

// ---- Search / Video ----

#[tauri::command]
pub async fn search_bili(
    state: State<'_, AppState>,
    keyword: String,
    page: u32,
) -> Result<SearchResultPage, SonoraError> {
    let mut res = state.bili.search_videos(&keyword, page).await?;
    for track in &mut res.items {
        if !track.cover_url.is_empty() {
            track.cover_hash = Some(cover_hash(&track.cover_url));
        }
    }
    Ok(res)
}

#[tauri::command]
pub async fn resolve_bili_input(
    state: State<'_, AppState>,
    input: String,
) -> Result<ResolvedBiliInput, SonoraError> {
    state.bili.resolve_bili_input(&input).await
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
    state: State<'_, AppState>,
    bvid: String,
    cid: i64,
    title: String,
    owner_name: String,
    force_refresh: Option<bool>,
) -> Result<LyricsEntry, SonoraError> {
    let track_key = format!("{bvid}:{cid}");
    let force = force_refresh.unwrap_or(false);
    if !force {
        if let Some(cached) = state.db.get_lyrics(&track_key).await? {
            if cached.source != "none" || !cached.content.is_empty() {
                return Ok(cached);
            }
        }
    }

    let now = now_secs();
    // 1. Bilibili native CC subtitle track (highest priority as requested).
    if let Ok(Some(lrc)) = state.bili.fetch_bili_cc_subtitle(&bvid, cid).await {
        let entry = LyricsEntry {
            track_key,
            source: "bili_cc".into(),
            format: "lrc".into(),
            content: lrc,
            offset_ms: 0,
            updated_at: now,
        };
        state.db.upsert_lyrics(&entry).await?;
        return Ok(entry);
    }

    let (clean_title, clean_artist) = clean_music_title(&title, &owner_name);

    // 2. LRCLIB synced lyrics
    if let Ok(candidates) = state.bili.search_lrclib(&clean_title, &clean_artist).await {
        if let Some(best) = candidates
            .iter()
            .find(|c| c.synced_lyrics.is_some())
            .or_else(|| candidates.first())
        {
            if let Some(content) = best.synced_lyrics.as_ref().or(best.plain_lyrics.as_ref()) {
                let format = if best.synced_lyrics.is_some() { "lrc" } else { "plain" };
                let entry = LyricsEntry {
                    track_key,
                    source: "lrclib".into(),
                    format: format.into(),
                    content: content.clone(),
                    offset_ms: 0,
                    updated_at: now,
                };
                state.db.upsert_lyrics(&entry).await?;
                return Ok(entry);
            }
        }
    }

    // 3. Netease public lyrics fallback
    let query = format!("{clean_artist} {clean_title}");
    if let Ok(candidates) = state.bili.search_netease_lyrics(&query).await {
        if let Some(best) = candidates.into_iter().next() {
            if let Some(content) = best.synced_lyrics.or(best.plain_lyrics) {
                let entry = LyricsEntry {
                    track_key,
                    source: "netease".into(),
                    format: "lrc".into(),
                    content,
                    offset_ms: 0,
                    updated_at: now,
                };
                state.db.upsert_lyrics(&entry).await?;
                return Ok(entry);
            }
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
    state.db.upsert_lyrics(&empty).await?;
    Ok(empty)
}

#[tauri::command]
pub async fn lyrics_search_candidates(
    state: State<'_, AppState>,
    query: String,
    artist: Option<String>,
) -> Result<Vec<LyricsCandidate>, SonoraError> {
    let mut results = state
        .bili
        .search_lrclib(&query, artist.as_deref().unwrap_or(""))
        .await
        .unwrap_or_default();
    if let Ok(mut ne) = state.bili.search_netease_lyrics(&query).await {
        results.append(&mut ne);
    }
    Ok(results)
}

#[tauri::command]
pub async fn lyrics_select_candidate(
    state: State<'_, AppState>,
    track_key: String,
    candidate: LyricsCandidate,
) -> Result<LyricsEntry, SonoraError> {
    let format = if candidate.synced_lyrics.is_some() {
        "lrc"
    } else {
        "plain"
    };
    let content = candidate
        .synced_lyrics
        .or(candidate.plain_lyrics)
        .unwrap_or_default();
    let entry = LyricsEntry {
        track_key,
        source: candidate.source,
        format: format.into(),
        content,
        offset_ms: 0,
        updated_at: now_secs(),
    };
    state.db.upsert_lyrics(&entry).await?;
    Ok(entry)
}

#[tauri::command]
pub async fn lyrics_set_offset(
    state: State<'_, AppState>,
    track_key: String,
    offset_ms: i64,
) -> Result<(), SonoraError> {
    state.db.set_lyrics_offset(&track_key, offset_ms, now_secs()).await
}

#[tauri::command]
pub async fn lyrics_import_lrc(
    state: State<'_, AppState>,
    track_key: String,
    content: String,
) -> Result<LyricsEntry, SonoraError> {
    let has_timestamps = content.contains('[')
        && content.lines().any(|line| {
            let t = line.trim_start();
            t.starts_with('[') && t.chars().nth(1).is_some_and(|c| c.is_ascii_digit())
        });
    let entry = LyricsEntry {
        track_key,
        source: "local".into(),
        format: if has_timestamps { "lrc" } else { "plain" }.into(),
        content,
        offset_ms: 0,
        updated_at: now_secs(),
    };
    state.db.upsert_lyrics(&entry).await?;
    Ok(entry)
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
        .send_command(AudioCommand::SetLoudnessNorm(settings.loudness_norm))
        .await;
    let _ = state
        .audio
        .send_command(AudioCommand::SetCrossfadeSecs(settings.crossfade_secs))
        .await;
    state.db.save_settings(&settings, now_secs()).await
}

#[tauri::command]
pub async fn cache_get_stats(state: State<'_, AppState>) -> Result<CacheStats, SonoraError> {
    state.cache.get_stats()
}

#[tauri::command]
pub async fn cache_clear(
    state: State<'_, AppState>,
    covers: bool,
    audio: bool,
) -> Result<CacheStats, SonoraError> {
    if covers {
        state.cache.clear_covers()?;
    }
    if audio {
        state.cache.clear_audio_files()?;
        state.db.clear_audio_cache_entries().await?;
    }
    state.cache.get_stats()
}

#[tauri::command]
pub async fn ui_set_visibility(state: State<'_, AppState>, visible: bool) -> Result<(), SonoraError> {
    state.audio.set_spectrum_subscribed(visible);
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
        app.state::<AppState>().audio.set_spectrum_subscribed(true);
    }
}

#[tauri::command]
pub fn window_hide_tray_menu(app: AppHandle) {
    if let Some(tray_win) = app.get_webview_window("tray-menu") {
        let _ = tray_win.hide();
    }
}

#[tauri::command]
pub fn app_quit(app: AppHandle) {
    app.exit(0);
}

#[tauri::command]
pub async fn perf_get_metrics(state: State<'_, AppState>) -> Result<PerfMetrics, SonoraError> {
    Ok(state.perf.sample(&state.audio, &state.cache).await)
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
            .background_color(Color(16, 18, 28, 0))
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
pub async fn theme_list_installed(state: State<'_, AppState>) -> Result<Vec<ThemeManifest>, SonoraError> {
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
pub async fn theme_delete(state: State<'_, AppState>, id: String) -> Result<ThemeManifest, SonoraError> {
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
pub async fn theme_export_json(state: State<'_, AppState>, id: String) -> Result<String, SonoraError> {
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
pub async fn theme_source_remove(state: State<'_, AppState>, id: String) -> Result<(), SonoraError> {
    state.db.delete_theme_source(&id).await
}

#[tauri::command]
pub async fn theme_catalog_fetch(state: State<'_, AppState>) -> Result<ThemeCatalogResult, SonoraError> {
    state.themes.fetch_catalog(&state.db).await
}

#[tauri::command]
pub async fn theme_install_from_url(
    state: State<'_, AppState>,
    url: String,
    apply_immediately: Option<bool>,
) -> Result<ThemeManifest, SonoraError> {
    let now = now_secs();
    let theme = state.themes.install_from_url(&state.db, &url, now).await?;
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
