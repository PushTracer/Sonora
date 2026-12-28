use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use sonora_bili::{is_video_invalid_error, BiliClient};
use sonora_shared::{
    normalize_clip_segments, normalize_clip_segments_clamped, FavFolder, FavSyncApplyOptions,
    FavSyncApplyResult, FavSyncCheckpoint, FavSyncCheckpointStatus, FavSyncPreview,
    FavoriteStateSnapshot, FolderKind, HeartToggleResult, InvalidScanReport, InvalidTrackEntry,
    SonoraError, SyncEvent, TrackReplacementPreview, TrackReplacementResult,
};
use sonora_store::{cover_hash, Database};
use tokio::sync::{broadcast, watch};
use tracing::warn;

use crate::auth::AuthManager;

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

/// Orchestrates L04 workflows:
/// - Explicit separation of local favorites vs remote Bilibili default folder writes.
/// - Account-isolated remote folder sync with resumable pagination checkpoints & conflict previews.
/// - Batch invalid video detection and replacement preserving clips & lyrics mappings.
#[derive(Clone)]
pub struct FavSyncService {
    db: Database,
    bili: BiliClient,
    auth: AuthManager,
    sync_tx: broadcast::Sender<SyncEvent>,
}

impl FavSyncService {
    pub fn new(
        db: Database,
        bili: BiliClient,
        auth: AuthManager,
        sync_tx: broadcast::Sender<SyncEvent>,
    ) -> Self {
        Self {
            db,
            bili,
            auth,
            sync_tx,
        }
    }

    /// Returns persisted local favorites + active account's remote default folder state.
    pub async fn get_favorite_state(&self) -> Result<FavoriteStateSnapshot, SonoraError> {
        let local_bvids = self.db.list_local_favorite_bvids().await?;
        let settings = self.db.get_settings().await?;
        let account_mid = self.auth.active_account_mid().await;

        let (remote_default_folder, remote_bvids) = if let Some(mid) = account_mid {
            let folder = self.db.get_default_fav_folder(mid).await?;
            let bvids = if let Some(ref f) = folder {
                self.db.list_folder_track_bvids(f.media_id).await?
            } else {
                Vec::new()
            };
            (folder, bvids)
        } else {
            (None, Vec::new())
        };

        Ok(FavoriteStateSnapshot {
            local_bvids,
            remote_default_folder,
            remote_bvids,
            sync_remote_on_heart: settings.sync_remote_favorite_on_heart,
            account_mid,
        })
    }

    pub async fn set_sync_remote_on_heart(&self, enabled: bool) -> Result<(), SonoraError> {
        let mut settings = self.db.get_settings().await?;
        settings.sync_remote_favorite_on_heart = enabled;
        self.db.save_settings(&settings, now_secs()).await?;
        let _ = self.sync_tx.send(SyncEvent::FavoriteStateChanged);
        Ok(())
    }

    /// Lists remote folders strictly scoped to the active account (empty when logged out).
    pub async fn list_cached_folders(&self) -> Result<Vec<FavFolder>, SonoraError> {
        let Some(mid) = self.auth.active_account_mid().await else {
            return Ok(Vec::new());
        };
        self.db.list_fav_folders_for_account(mid).await
    }

    /// Fetches and persists all remote folders for the active account with epoch-guarded isolation.
    pub async fn sync_remote_folders(&self) -> Result<Vec<FavFolder>, SonoraError> {
        let epoch = self.auth.current_epoch();
        let mid = self.auth.require_authenticated_mid().await?;

        let mut folders = self.bili.list_created_folders(mid).await?;
        let mut page = 1u32;
        loop {
            match self.bili.list_collected_folders(mid, page).await {
                Ok((batch, has_more)) => {
                    folders.extend(batch);
                    if !has_more || page >= 10 {
                        break;
                    }
                    page += 1;
                }
                Err(e) => {
                    warn!("collected folders page {page} failed during sync: {e}");
                    break;
                }
            }
        }

        if self.auth.current_epoch() != epoch {
            return Err(SonoraError::Cancelled);
        }

        for folder in &mut folders {
            folder.account_mid = mid;
            if let Some(ref url) = folder.cover_url {
                folder.cover_hash = Some(cover_hash(url));
            }
        }

        self.db.replace_fav_folders(mid, &folders).await?;
        let _ = self.sync_tx.send(SyncEvent::FoldersSynced {
            count: folders.len(),
        });
        let _ = self.sync_tx.send(SyncEvent::FavoriteStateChanged);
        self.db.list_fav_folders_for_account(mid).await
    }

    /// Resolves the active account's Bilibili default created folder (from cache or remote).
    pub async fn ensure_remote_default_folder(&self) -> Result<FavFolder, SonoraError> {
        let epoch = self.auth.current_epoch();
        let mid = self.auth.require_authenticated_mid().await?;

        if let Some(cached) = self.db.get_default_fav_folder(mid).await? {
            return Ok(cached);
        }

        let mut created = self.bili.list_created_folders(mid).await?;
        if self.auth.current_epoch() != epoch {
            return Err(SonoraError::Cancelled);
        }
        for f in &mut created {
            f.account_mid = mid;
            if let Some(ref url) = f.cover_url {
                f.cover_hash = Some(cover_hash(url));
            }
        }
        if created.is_empty() {
            return Err(SonoraError::NotFound(
                "未找到 B 站默认收藏夹，请先在 B 站创建一个收藏夹".into(),
            ));
        }

        // Preserve any already-cached collected/season folders while updating created folders.
        let existing = self.db.list_fav_folders_for_account(mid).await?;
        let mut merged = created.clone();
        for f in existing {
            if f.kind != FolderKind::Created {
                merged.push(f);
            }
        }
        self.db.replace_fav_folders(mid, &merged).await?;
        let _ = self.sync_tx.send(SyncEvent::FoldersSynced {
            count: merged.len(),
        });

        self.db
            .get_default_fav_folder(mid)
            .await?
            .or_else(|| created.into_iter().next())
            .ok_or_else(|| SonoraError::NotFound("未找到 B 站默认收藏夹".into()))
    }

    /// Toggles local favorite (always persisted locally) and optionally writes to Bilibili's
    /// remote default folder when `sync_remote` is explicitly enabled.
    pub async fn toggle_heart(
        &self,
        bvid: &str,
        cid: i64,
        aid: i64,
        sync_remote_override: Option<bool>,
    ) -> Result<HeartToggleResult, SonoraError> {
        let bvid_trimmed = bvid.trim();
        if bvid_trimmed.is_empty() {
            return Err(SonoraError::InvalidInput("曲目 BV 号不能为空".into()));
        }

        let was_local = self.db.is_local_favorited(bvid_trimmed).await?;
        let next_local = !was_local;
        let now = now_secs();
        self.db
            .set_local_favorite(bvid_trimmed, cid, aid, next_local, now)
            .await?;

        let settings = self.db.get_settings().await?;
        let should_sync_remote =
            sync_remote_override.unwrap_or(settings.sync_remote_favorite_on_heart);

        if !should_sync_remote {
            let _ = self.sync_tx.send(SyncEvent::FavoriteStateChanged);
            return Ok(HeartToggleResult {
                bvid: bvid_trimmed.to_string(),
                local_favorited: next_local,
                remote_attempted: false,
                remote_favorited: None,
                remote_error: None,
                remote_folder_title: None,
            });
        }

        match self
            .write_remote_default_favorite(bvid_trimmed, aid, next_local)
            .await
        {
            Ok(folder_title) => {
                let _ = self.sync_tx.send(SyncEvent::FavoriteStateChanged);
                Ok(HeartToggleResult {
                    bvid: bvid_trimmed.to_string(),
                    local_favorited: next_local,
                    remote_attempted: true,
                    remote_favorited: Some(next_local),
                    remote_error: None,
                    remote_folder_title: Some(folder_title),
                })
            }
            Err(err) => {
                let _ = self.sync_tx.send(SyncEvent::FavoriteStateChanged);
                Ok(HeartToggleResult {
                    bvid: bvid_trimmed.to_string(),
                    local_favorited: next_local,
                    remote_attempted: true,
                    remote_favorited: None,
                    remote_error: Some(err.to_string()),
                    remote_folder_title: None,
                })
            }
        }
    }

    /// Explicitly adds or removes a track from the active account's remote Bilibili default folder
    /// without altering local favorite status.
    pub async fn toggle_remote_default_favorite(
        &self,
        bvid: &str,
        aid: i64,
        desired: Option<bool>,
    ) -> Result<HeartToggleResult, SonoraError> {
        let bvid_trimmed = bvid.trim();
        let folder = self.ensure_remote_default_folder().await?;
        let existing_bvids = self.db.list_folder_track_bvids(folder.media_id).await?;
        let currently_remote = existing_bvids.iter().any(|b| b == bvid_trimmed);
        let target_remote = desired.unwrap_or(!currently_remote);

        let folder_title = self
            .write_remote_default_favorite(bvid_trimmed, aid, target_remote)
            .await?;
        let local_favorited = self.db.is_local_favorited(bvid_trimmed).await?;
        let _ = self.sync_tx.send(SyncEvent::FavoriteStateChanged);

        Ok(HeartToggleResult {
            bvid: bvid_trimmed.to_string(),
            local_favorited,
            remote_attempted: true,
            remote_favorited: Some(target_remote),
            remote_error: None,
            remote_folder_title: Some(folder_title),
        })
    }

    async fn write_remote_default_favorite(
        &self,
        bvid: &str,
        aid: i64,
        favorited: bool,
    ) -> Result<String, SonoraError> {
        let epoch = self.auth.current_epoch();
        let folder = self.ensure_remote_default_folder().await?;

        let mut resolved_track = self.db.get_track_by_bvid(bvid).await?;
        let mut resolved_aid = if aid > 0 {
            aid
        } else {
            resolved_track.as_ref().map(|t| t.aid).unwrap_or(0)
        };
        if resolved_aid <= 0 {
            let (track, parts) = self.bili.get_video_view(bvid).await?;
            resolved_aid = track.aid;
            let _ = self.db.upsert_track(&track).await;
            let _ = self.db.replace_track_parts(&track.bvid, &parts).await;
            resolved_track = Some(track);
        }
        if resolved_aid <= 0 {
            return Err(SonoraError::InvalidInput(format!(
                "无法获取 {bvid} 的 av 号，无法写入 B 站收藏夹"
            )));
        }

        let add_ids = if favorited {
            vec![folder.media_id]
        } else {
            Vec::new()
        };
        let del_ids = if favorited {
            Vec::new()
        } else {
            vec![folder.media_id]
        };

        self.bili
            .deal_resource(resolved_aid, &add_ids, &del_ids)
            .await?;

        if self.auth.current_epoch() != epoch {
            return Err(SonoraError::Cancelled);
        }

        self.db
            .set_folder_track_membership(
                folder.media_id,
                resolved_track.as_ref(),
                bvid,
                favorited,
                now_secs(),
            )
            .await?;

        Ok(folder.title)
    }

    /// Streams remote folder pages with persistent checkpoints (resumable after failure or pause)
    /// and returns a dry-run incremental sync & conflict preview.
    /// Never proposes deletions unless pagination finished completely (`!has_more`).
    #[allow(clippy::too_many_arguments)]
    pub async fn sync_folder_incremental(
        &self,
        media_id: i64,
        kind: FolderKind,
        folder_title: &str,
        target_playlist_id: Option<String>,
        reset: bool,
        max_pages: Option<u32>,
    ) -> Result<FavSyncPreview, SonoraError> {
        let epoch = self.auth.current_epoch();
        let mid = self.auth.require_authenticated_mid().await?;

        if reset {
            self.db.delete_fav_sync_checkpoint(mid, media_id).await?;
        }

        let (mut cp, mut staged) = match self.db.get_fav_sync_checkpoint(mid, media_id).await? {
            Some((existing_cp, existing_items)) => (existing_cp, existing_items),
            None => (
                FavSyncCheckpoint {
                    account_mid: mid,
                    media_id,
                    kind,
                    target_playlist_id: target_playlist_id.clone(),
                    last_completed_page: 0,
                    has_more: true,
                    staged_count: 0,
                    status: FavSyncCheckpointStatus::InProgress,
                    last_error: None,
                    updated_at: now_secs(),
                },
                Vec::new(),
            ),
        };

        if target_playlist_id.is_some() {
            cp.target_playlist_id = target_playlist_id.clone();
        }

        let mut seen: HashSet<String> = staged.iter().map(|i| i.track.bvid.clone()).collect();
        let max_steps = max_pages.unwrap_or(100).max(1);
        let mut steps_done = 0u32;

        while cp.has_more && steps_done < max_steps {
            if self.auth.current_epoch() != epoch {
                return Err(SonoraError::Cancelled);
            }
            let next_page = cp.last_completed_page + 1;
            let page_res = if kind == FolderKind::Season {
                self.bili.list_season_resources(media_id, next_page).await
            } else {
                self.bili.list_folder_resources(media_id, next_page).await
            };

            if self.auth.current_epoch() != epoch {
                return Err(SonoraError::Cancelled);
            }

            match page_res {
                Ok((mut batch, has_more)) => {
                    for item in &mut batch {
                        if !item.track.cover_url.is_empty() {
                            item.track.cover_hash = Some(cover_hash(&item.track.cover_url));
                        }
                        if seen.insert(item.track.bvid.clone()) {
                            let mut normalized = item.clone();
                            normalized.position = staged.len() as i64;
                            staged.push(normalized);
                        }
                    }

                    let finished = !has_more || batch.is_empty();
                    cp.last_completed_page = next_page;
                    cp.has_more = !finished;
                    cp.staged_count = staged.len();
                    cp.last_error = None;
                    cp.status = if finished {
                        FavSyncCheckpointStatus::Completed
                    } else {
                        FavSyncCheckpointStatus::Paused
                    };
                    cp.updated_at = now_secs();
                    self.db.save_fav_sync_checkpoint(&cp, &staged).await?;
                    steps_done += 1;
                }
                Err(err) => {
                    cp.status = FavSyncCheckpointStatus::Failed;
                    cp.has_more = true;
                    cp.staged_count = staged.len();
                    cp.last_error = Some(format!("第 {next_page} 页拉取失败：{err}"));
                    cp.updated_at = now_secs();
                    self.db.save_fav_sync_checkpoint(&cp, &staged).await?;
                    break;
                }
            }
        }

        self.db
            .compute_fav_sync_preview(
                mid,
                media_id,
                folder_title,
                kind,
                cp.target_playlist_id.as_deref(),
            )
            .await
    }

    pub async fn get_sync_checkpoint(
        &self,
        media_id: i64,
    ) -> Result<Option<FavSyncCheckpoint>, SonoraError> {
        let Some(mid) = self.auth.active_account_mid().await else {
            return Ok(None);
        };
        Ok(self
            .db
            .get_fav_sync_checkpoint(mid, media_id)
            .await?
            .map(|(cp, _)| cp))
    }

    pub async fn apply_sync_preview(
        &self,
        options: &FavSyncApplyOptions,
    ) -> Result<FavSyncApplyResult, SonoraError> {
        let mid = self.auth.require_authenticated_mid().await?;
        let res = self
            .db
            .apply_fav_sync_preview(mid, options, now_secs())
            .await?;
        let _ = self.sync_tx.send(SyncEvent::FolderTracksSynced {
            media_id: options.media_id,
            count: res.added_count + res.updated_count,
        });
        let _ = self.sync_tx.send(SyncEvent::FavoriteStateChanged);
        Ok(res)
    }

    pub async fn discard_sync_checkpoint(&self, media_id: i64) -> Result<(), SonoraError> {
        let Some(mid) = self.auth.active_account_mid().await else {
            return Ok(());
        };
        self.db.delete_fav_sync_checkpoint(mid, media_id).await
    }

    /// Scans local playlist tracks (optionally probing Bilibili `/view`) to find invalid videos.
    /// Network/rate-limit errors are recorded in `check_failed_bvids` and NEVER falsely mark a video invalid.
    pub async fn scan_invalid_tracks(
        &self,
        playlist_id: Option<&str>,
        check_remote: bool,
        mut cancel_rx: Option<watch::Receiver<bool>>,
    ) -> Result<InvalidScanReport, SonoraError> {
        let entries = self.db.list_library_tracks_for_scan(playlist_id).await?;
        let mut invalid_items = Vec::new();
        let mut check_failed_bvids = Vec::new();
        let mut scanned_count = 0usize;
        let mut checked_bvids: HashSet<String> = HashSet::new();
        let mut remote_status_cache: std::collections::HashMap<String, Result<bool, ()>> =
            std::collections::HashMap::new();

        for (bvid, cid, mut track, playlist_ids, item_ids) in entries {
            if bvid.starts_with("seg_") || bvid.starts_with("local_") {
                continue;
            }
            if let Some(ref rx) = cancel_rx {
                if *rx.borrow() {
                    return Err(SonoraError::Cancelled);
                }
            }
            scanned_count += 1;
            let mut is_invalid = track.is_invalid || track.title.trim() == "已失效视频";
            let mut reason = if is_invalid {
                "本地元数据标记为已失效".to_string()
            } else {
                String::new()
            };

            if check_remote {
                if let Some(cached) = remote_status_cache.get(&bvid) {
                    if let Ok(inv) = cached {
                        is_invalid = *inv;
                        if is_invalid && reason.is_empty() {
                            reason = "B 站稿件已下架或不可访问".into();
                        }
                    }
                } else {
                    checked_bvids.insert(bvid.clone());
                    let view_res = if let Some(ref mut rx) = cancel_rx {
                        tokio::select! {
                            biased;
                            _ = async {
                                while !*rx.borrow() {
                                    if rx.changed().await.is_err() {
                                        break;
                                    }
                                }
                            } => return Err(SonoraError::Cancelled),
                            res = self.bili.get_video_view(&bvid) => res,
                        }
                    } else {
                        self.bili.get_video_view(&bvid).await
                    };

                    match view_res {
                        Ok((mut fresh, parts)) => {
                            if parts.is_empty() {
                                is_invalid = true;
                                reason = "稿件无有效分 P".into();
                                let _ = self.db.set_track_invalid(&bvid, true, now_secs()).await;
                                remote_status_cache.insert(bvid.clone(), Ok(true));
                            } else {
                                is_invalid = false;
                                if !fresh.cover_url.is_empty() {
                                    fresh.cover_hash = Some(cover_hash(&fresh.cover_url));
                                }
                                let _ = self.db.upsert_track(&fresh).await;
                                let _ = self.db.replace_track_parts(&fresh.bvid, &parts).await;
                                track = fresh;
                                remote_status_cache.insert(bvid.clone(), Ok(false));
                            }
                        }
                        Err(err) if is_video_invalid_error(&err) => {
                            is_invalid = true;
                            reason = format!("B 站接口返回不可用：{err}");
                            let _ = self.db.set_track_invalid(&bvid, true, now_secs()).await;
                            remote_status_cache.insert(bvid.clone(), Ok(true));
                        }
                        Err(_) => {
                            // Network/rate-limit failure: never falsely flag as invalid!
                            check_failed_bvids.push(bvid.clone());
                            remote_status_cache.insert(bvid.clone(), Err(()));
                        }
                    }
                }
            }

            if is_invalid {
                let has_clips = self.db.track_has_any_clip(&bvid).await?;
                let has_lyrics = self.db.track_has_any_lyrics(&bvid, cid).await?;
                invalid_items.push(InvalidTrackEntry {
                    bvid,
                    cid,
                    title: track.title,
                    owner_name: track.owner_name,
                    duration_sec: track.duration_sec,
                    playlist_ids,
                    item_ids,
                    has_clips,
                    has_lyrics,
                    reason,
                });
            }
        }

        Ok(InvalidScanReport {
            scanned_count,
            invalid_items,
            check_failed_bvids,
        })
    }

    /// Previews replacing an invalid/old track with a candidate link/BV/AV, comparing duration,
    /// parts, clip bounds, and lyrics mappings before the user confirms.
    pub async fn preview_replace_track(
        &self,
        old_bvid: &str,
        old_cid: i64,
        new_input: &str,
        explicit_new_cid: Option<i64>,
    ) -> Result<TrackReplacementPreview, SonoraError> {
        let mut resolved = self.bili.resolve_bili_video(new_input).await?;
        if !resolved.track.cover_url.is_empty() {
            resolved.track.cover_hash = Some(cover_hash(&resolved.track.cover_url));
        }

        let old_track = self.db.get_track_by_bvid(old_bvid).await?;
        let old_parts = self.db.get_track_parts(old_bvid).await.unwrap_or_default();
        let old_duration_sec = if old_cid > 0 {
            old_parts
                .iter()
                .find(|p| p.cid == old_cid)
                .map(|p| p.duration_sec)
                .filter(|&d| d > 0)
                .or_else(|| old_track.as_ref().map(|t| t.duration_sec))
                .unwrap_or(0)
        } else {
            old_track.as_ref().map(|t| t.duration_sec).unwrap_or(0)
        };
        let old_title = old_track
            .as_ref()
            .map(|t| t.title.clone())
            .unwrap_or_else(|| old_bvid.to_string());

        let selected_part = if let Some(cid) = explicit_new_cid.filter(|&c| c > 0) {
            resolved.parts.iter().find(|p| p.cid == cid).cloned()
        } else {
            resolved.selected_part.clone()
        };

        let new_duration_sec = selected_part
            .as_ref()
            .map(|p| p.duration_sec)
            .filter(|&d| d > 0)
            .unwrap_or(resolved.track.duration_sec);
        let duration_diff_sec = new_duration_sec - old_duration_sec;

        let affected_playlist_items = self
            .db
            .count_affected_playlist_items(old_bvid, old_cid)
            .await?;

        let existing_clip = self.db.get_track_clip(old_bvid, old_cid).await?;
        let existing_clip_segments = existing_clip
            .map(|c| normalize_clip_segments(c.segments))
            .unwrap_or_default();
        let max_dur_ms = if new_duration_sec > 0 {
            Some((new_duration_sec as u64) * 1000)
        } else {
            None
        };
        let migrated_clip_segments =
            normalize_clip_segments_clamped(existing_clip_segments.clone(), max_dur_ms);
        let clip_clamped_warning =
            !existing_clip_segments.is_empty() && migrated_clip_segments != existing_clip_segments;
        let has_default_clip = self.db.get_track_clip_exact(old_bvid, 0).await?.is_some();

        let (has_lyrics_cache, has_lyrics_user_draft, lyrics_revisions_count) = self
            .db
            .inspect_lyrics_for_replacement(old_bvid, old_cid)
            .await?;

        Ok(TrackReplacementPreview {
            old_bvid: old_bvid.to_string(),
            old_cid,
            old_title,
            old_duration_sec,
            new_track: resolved.track,
            new_parts: resolved.parts,
            selected_part,
            page_out_of_range: resolved.page_out_of_range && explicit_new_cid.is_none(),
            page_warning: if explicit_new_cid.is_some() {
                None
            } else {
                resolved.warning
            },
            duration_diff_sec,
            affected_playlist_items,
            existing_clip_segments,
            migrated_clip_segments,
            clip_clamped_warning,
            has_default_clip,
            has_lyrics_cache,
            has_lyrics_user_draft,
            lyrics_revisions_count,
        })
    }

    /// Commits the user-confirmed replacement atomically, migrating clips and lyrics mappings.
    pub async fn apply_replace_track(
        &self,
        old_bvid: &str,
        old_cid: i64,
        new_input: &str,
        explicit_new_cid: Option<i64>,
        migrate_clips: bool,
        migrate_lyrics: bool,
    ) -> Result<TrackReplacementResult, SonoraError> {
        let mut resolved = self.bili.resolve_bili_video(new_input).await?;
        if !resolved.track.cover_url.is_empty() {
            resolved.track.cover_hash = Some(cover_hash(&resolved.track.cover_url));
        }

        let target_cid = if let Some(cid) = explicit_new_cid.filter(|&c| c > 0) {
            cid
        } else if resolved.page_out_of_range {
            return Err(SonoraError::InvalidInput(resolved.warning.unwrap_or_else(
                || "指定分 P 超出范围，请先选择有效的替代分 P".into(),
            )));
        } else if let Some(ref part) = resolved.selected_part {
            part.cid
        } else {
            resolved.parts.first().map(|p| p.cid).unwrap_or(0)
        };

        let result = self
            .db
            .replace_track_preserving_mappings(
                old_bvid,
                old_cid,
                &resolved.track,
                &resolved.parts,
                target_cid,
                migrate_clips,
                migrate_lyrics,
                now_secs(),
            )
            .await?;

        let _ = self.sync_tx.send(SyncEvent::FavoriteStateChanged);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use super::*;
    use sonora_shared::{AccountInfo, LocalPlaylistItem, Track, TrackClipSegment, VipInfo};
    use sonora_store::{CredentialStore, MemoryCredentialStore, StoredCredentials};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    struct MockFavServerState {
        deal_log: Mutex<Vec<String>>,
        fail_deal: AtomicBool,
        page_requests: Mutex<Vec<u32>>,
        fail_page2_once: AtomicBool,
    }

    async fn spawn_mock_fav_server(
        state: Arc<MockFavServerState>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let st = state.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 8192];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let first_line = req.lines().next().unwrap_or("");
                    let path = first_line.split_whitespace().nth(1).unwrap_or("/");
                    let req_body = req.split("\r\n\r\n").nth(1).unwrap_or("").to_string();

                    let (status, body) = if path.starts_with("/x/v3/fav/folder/created/list-all") {
                        // First folder is NON-default (`attr: 2`), second folder is TRUE default (`attr: 0`).
                        (
                            "200 OK",
                            r#"{"code":0,"message":"0","data":{"list":[
                                {"id":9001,"mid":101,"title":"自定义音乐夹","intro":"","cover":"","media_count":10,"attr":2},
                                {"id":9000,"mid":101,"title":"默认收藏夹","intro":"","cover":"","media_count":2,"attr":0}
                            ]}}"#
                                .to_string(),
                        )
                    } else if path.starts_with("/x/v3/fav/folder/collected/list") {
                        (
                            "200 OK",
                            r#"{"code":0,"message":"0","data":{"list":[],"has_more":false}}"#
                                .to_string(),
                        )
                    } else if path.starts_with("/x/v3/fav/resource/deal") {
                        st.deal_log.lock().unwrap().push(req_body);
                        if st.fail_deal.load(Ordering::SeqCst) {
                            (
                                "500 Internal Server Error",
                                r#"{"code":-500,"message":"fail"}"#.to_string(),
                            )
                        } else {
                            (
                                "200 OK",
                                r#"{"code":0,"message":"0","data":{"prompt":false}}"#.to_string(),
                            )
                        }
                    } else if path.starts_with("/x/v3/fav/resource/list") {
                        let pn: u32 = path
                            .split("pn=")
                            .nth(1)
                            .and_then(|s| s.split('&').next())
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(1);
                        st.page_requests.lock().unwrap().push(pn);
                        if pn == 1 {
                            (
                                "200 OK",
                                r#"{"code":0,"message":"0","data":{"has_more":true,"medias":[
                                    {"id":1,"bvid":"BV1KEEP00001","title":"Remote Keep Updated","cover":"","duration":200,"page":1,"attr":0,"fav_time":100,"upper":{"mid":1,"name":"UP1"}}
                                ]}}"#
                                    .to_string(),
                            )
                        } else if pn == 2 {
                            if st.fail_page2_once.swap(false, Ordering::SeqCst) {
                                (
                                    "502 Bad Gateway",
                                    r#"{"code":-502,"message":"temp fail"}"#.to_string(),
                                )
                            } else {
                                (
                                    "200 OK",
                                    r#"{"code":0,"message":"0","data":{"has_more":false,"medias":[
                                        {"id":2,"bvid":"BV1NEW000002","title":"Remote New Song","cover":"","duration":180,"page":1,"attr":0,"fav_time":101,"upper":{"mid":2,"name":"UP2"}}
                                    ]}}"#
                                        .to_string(),
                                )
                            }
                        } else {
                            (
                                "200 OK",
                                r#"{"code":0,"message":"0","data":{"has_more":false,"medias":[]}}"#
                                    .to_string(),
                            )
                        }
                    } else if path.starts_with("/x/web-interface/view") {
                        if path.contains("BV1DEAD00001") {
                            (
                                "200 OK",
                                r#"{"code":62002,"message":"稿件不可见","data":null}"#.to_string(),
                            )
                        } else if path.contains("BV1FLAKY0002") {
                            (
                                "503 Service Unavailable",
                                r#"{"code":-503,"message":"network blip"}"#.to_string(),
                            )
                        } else {
                            (
                                "200 OK",
                                r#"{"code":0,"message":"0","data":{"bvid":"BV1LIVE00003","aid":3030,"title":"补档音源","pic":"","duration":150,"videos":1,"owner":{"mid":9,"name":"ReUploader"},"pages":[{"cid":333,"page":1,"part":"完整版","duration":150}]}}"#
                                    .to_string(),
                            )
                        }
                    } else if path.starts_with("/x/web-interface/nav") {
                        (
                            "200 OK",
                            r#"{"code":0,"message":"0","data":{"isLogin":true,"mid":101,"uname":"Alice","face":"","vipStatus":1,"vipType":2}}"#
                                .to_string(),
                        )
                    } else if path.starts_with("/x/passport-login/web/cookie/info") {
                        (
                            "200 OK",
                            r#"{"code":0,"message":"0","data":{"refresh":false,"timestamp":null}}"#
                                .to_string(),
                        )
                    } else {
                        ("404 Not Found", "{}".to_string())
                    };

                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });
        (format!("http://{addr}"), handle)
    }

    async fn setup_verified_service(base: &str) -> (Database, AuthManager, FavSyncService) {
        let db = Database::open_in_memory().await.unwrap();
        db.ensure_default_library(100).await.unwrap();
        db.upsert_account(&AccountInfo {
            mid: 101,
            uname: "Alice".into(),
            face_url: String::new(),
            face_hash: None,
            vip: VipInfo::default(),
            updated_at: 100,
        })
        .await
        .unwrap();
        let keychain: Arc<dyn CredentialStore> = Arc::new(MemoryCredentialStore::default());
        keychain
            .save(&StoredCredentials {
                sessdata: "s".into(),
                bili_jct: "csrf_101".into(),
                dede_user_id: "101".into(),
                dede_user_id_ck_md5: "m".into(),
                refresh_token: "r".into(),
            })
            .unwrap();
        let (sync_tx, _) = broadcast::channel(32);
        let bili = BiliClient::new_with_base_urls(base, base).unwrap();
        let auth =
            AuthManager::new_and_hydrate(db.clone(), bili.clone(), keychain, None, sync_tx.clone())
                .await;
        let _ = auth.verify_session().await;
        let svc = FavSyncService::new(db.clone(), bili, auth.clone(), sync_tx);
        (db, auth, svc)
    }

    #[tokio::test]
    async fn l04_heart_local_vs_remote_default_folder_and_failure_honesty() {
        let srv = Arc::new(MockFavServerState {
            deal_log: Mutex::new(Vec::new()),
            fail_deal: AtomicBool::new(false),
            page_requests: Mutex::new(Vec::new()),
            fail_page2_once: AtomicBool::new(false),
        });
        let (base, handle) = spawn_mock_fav_server(srv.clone()).await;
        let (db, _auth, svc) = setup_verified_service(&base).await;

        db.upsert_track(&Track {
            bvid: "BV1HEART0001".into(),
            aid: 7777,
            title: "Heart Song".into(),
            owner_mid: 1,
            owner_name: "Singer".into(),
            cover_url: String::new(),
            cover_hash: None,
            duration_sec: 180,
            page_count: 1,
            is_invalid: false,
            palette: None,
            updated_at: 100,
        })
        .await
        .unwrap();

        // 1. Default mode (`sync_remote_on_heart = false`): local favorite only, ZERO remote writes!
        let r1 = svc
            .toggle_heart("BV1HEART0001", 0, 7777, None)
            .await
            .unwrap();
        assert!(r1.local_favorited);
        assert!(!r1.remote_attempted);
        assert!(srv.deal_log.lock().unwrap().is_empty());

        // 2. Enable remote sync -> picks TRUE default folder `9000` (attr=0), NOT `9001` (attr=2)!
        svc.set_sync_remote_on_heart(true).await.unwrap();
        // Toggle off -> removes locally & sends del_media_ids=9000.
        let r2 = svc
            .toggle_heart("BV1HEART0001", 0, 7777, None)
            .await
            .unwrap();
        assert!(!r2.local_favorited);
        assert!(r2.remote_attempted);
        assert_eq!(r2.remote_favorited, Some(false));
        assert_eq!(r2.remote_folder_title.as_deref(), Some("默认收藏夹"));
        {
            let log = srv.deal_log.lock().unwrap();
            assert_eq!(log.len(), 1);
            assert!(log[0].contains("del_media_ids=9000"), "got {}", log[0]);
        }

        // Toggle on -> adds locally & sends add_media_ids=9000, cached in favorite state snapshot.
        let r3 = svc
            .toggle_heart("BV1HEART0001", 0, 7777, None)
            .await
            .unwrap();
        assert!(r3.local_favorited);
        assert_eq!(r3.remote_favorited, Some(true));
        let snap = svc.get_favorite_state().await.unwrap();
        assert!(snap.local_bvids.contains(&"BV1HEART0001".to_string()));
        assert!(snap.remote_bvids.contains(&"BV1HEART0001".to_string()));
        assert_eq!(snap.remote_default_folder.unwrap().media_id, 9000);

        // 3. When remote write fails, local state updates honestly and remote_error is surfaced!
        srv.fail_deal.store(true, Ordering::SeqCst);
        let r4 = svc
            .toggle_heart("BV1HEART0001", 0, 7777, None)
            .await
            .unwrap();
        assert!(!r4.local_favorited);
        assert!(r4.remote_attempted);
        assert!(r4.remote_favorited.is_none());
        assert!(r4.remote_error.is_some());

        handle.abort();
    }

    #[tokio::test]
    async fn l04_paginated_resume_incomplete_no_delete_invalid_scan_and_replace_e2e() {
        let srv = Arc::new(MockFavServerState {
            deal_log: Mutex::new(Vec::new()),
            fail_deal: AtomicBool::new(false),
            page_requests: Mutex::new(Vec::new()),
            fail_page2_once: AtomicBool::new(true),
        });
        let (base, handle) = spawn_mock_fav_server(srv.clone()).await;
        let (db, _auth, svc) = setup_verified_service(&base).await;

        let pl = db
            .create_local_playlist("pl_e2e", "E2E Playlist", "", 100)
            .await
            .unwrap();
        for (bvid, title) in [
            ("BV1KEEP00001", "Local Keep"),
            ("BV1DEAD00001", "Dead Track"),
            ("BV1FLAKY0002", "Flaky Network Track"),
        ] {
            db.upsert_track(&Track {
                bvid: bvid.into(),
                aid: 10,
                title: title.into(),
                owner_mid: 1,
                owner_name: "UP".into(),
                cover_url: String::new(),
                cover_hash: None,
                duration_sec: 200,
                page_count: 1,
                is_invalid: false,
                palette: None,
                updated_at: 100,
            })
            .await
            .unwrap();
        }
        db.append_local_playlist_items_tx(
            &pl.id,
            &[
                LocalPlaylistItem {
                    item_id: "pli_1".into(),
                    playlist_id: pl.id.clone(),
                    bvid: "BV1KEEP00001".into(),
                    cid: 11,
                    segment_id: None,
                    custom_title: Some("手改标题".into()),
                    custom_artist: Some("手改歌手".into()),
                    custom_album: None,
                    custom_cover_hash: None,
                    tags: vec!["收藏".into()],
                    position: 0,
                    added_at: 100,
                },
                LocalPlaylistItem {
                    item_id: "pli_2".into(),
                    playlist_id: pl.id.clone(),
                    bvid: "BV1DEAD00001".into(),
                    cid: 22,
                    segment_id: None,
                    custom_title: Some("珍贵剪辑曲目".into()),
                    custom_artist: None,
                    custom_album: None,
                    custom_cover_hash: None,
                    tags: Vec::new(),
                    position: 1,
                    added_at: 101,
                },
                LocalPlaylistItem {
                    item_id: "pli_3".into(),
                    playlist_id: pl.id.clone(),
                    bvid: "BV1FLAKY0002".into(),
                    cid: 33,
                    segment_id: None,
                    custom_title: None,
                    custom_artist: None,
                    custom_album: None,
                    custom_cover_hash: None,
                    tags: Vec::new(),
                    position: 2,
                    added_at: 102,
                },
            ],
            true,
            102,
        )
        .await
        .unwrap();

        // 1. First sync fails on page 2 -> saves checkpoint at page 1, MUST NOT propose deletions.
        let p1 = svc
            .sync_folder_incremental(
                9000,
                FolderKind::Created,
                "默认收藏夹",
                Some(pl.id.clone()),
                true,
                None,
            )
            .await
            .unwrap();
        assert!(!p1.complete);
        assert_eq!(p1.loaded_pages, 1);
        assert!(p1.last_error.is_some());
        assert!(p1.remote_removed.is_empty());

        // 2. Resume (`reset = false`) starts at page 2 (does NOT re-fetch page 1!) and completes cleanly.
        let p2 = svc
            .sync_folder_incremental(
                9000,
                FolderKind::Created,
                "默认收藏夹",
                Some(pl.id.clone()),
                false,
                None,
            )
            .await
            .unwrap();
        assert!(p2.complete);
        assert_eq!(p2.loaded_pages, 2);
        assert_eq!(p2.to_add.len(), 1);
        assert_eq!(p2.to_add[0].track.bvid, "BV1NEW000002");
        assert_eq!(p2.remote_removed.len(), 2);
        // Verify page 1 was fetched ONLY ONCE across both runs!
        assert_eq!(*srv.page_requests.lock().unwrap(), vec![1, 2, 2]);

        // Apply adding new item while preserving custom fields and NOT deleting local tracks.
        let apply_res = svc
            .apply_sync_preview(&FavSyncApplyOptions {
                media_id: 9000,
                target_playlist_id: Some(pl.id.clone()),
                add_new: true,
                remove_missing_from_playlist: false,
                preserve_local_custom_fields: true,
                skip_invalid_new: false,
            })
            .await
            .unwrap();
        assert_eq!(apply_res.added_count, 1);
        assert_eq!(apply_res.removed_count, 0);
        assert_eq!(apply_res.preserved_custom_count, 1);

        // 3. Batch invalid scan: `BV1DEAD00001` (code 62002) -> invalid; `BV1FLAKY0002` (HTTP 503) -> check_failed (NOT invalid!).
        db.save_track_clip(
            "BV1DEAD00001",
            22,
            &[TrackClipSegment {
                start_ms: 5_000,
                end_ms: 190_000,
            }],
            110,
        )
        .await
        .unwrap();
        db.save_user_lyrics(
            "BV1DEAD00001:22",
            "lrc",
            "[00:05.00]旧视频手写歌词",
            Some(300),
            "手写",
            111,
        )
        .await
        .unwrap();

        let scan = svc
            .scan_invalid_tracks(Some(&pl.id), true, None)
            .await
            .unwrap();
        assert_eq!(scan.invalid_items.len(), 1);
        assert_eq!(scan.invalid_items[0].bvid, "BV1DEAD00001");
        assert!(scan.invalid_items[0].has_clips);
        assert!(scan.invalid_items[0].has_lyrics);
        assert_eq!(scan.check_failed_bvids, vec!["BV1FLAKY0002".to_string()]);
        assert!(
            !db.get_track_by_bvid("BV1FLAKY0002")
                .await
                .unwrap()
                .unwrap()
                .is_invalid
        );

        // 4. Preview & apply replacement -> clamps 190s clip to 150s and preserves lyrics + offset!
        let rep_prev = svc
            .preview_replace_track("BV1DEAD00001", 22, "BV1LIVE00003", None)
            .await
            .unwrap();
        assert_eq!(rep_prev.duration_diff_sec, -50);
        assert!(rep_prev.clip_clamped_warning);
        assert!(rep_prev.has_lyrics_user_draft);
        assert_eq!(rep_prev.affected_playlist_items, 1);

        let rep_res = svc
            .apply_replace_track("BV1DEAD00001", 22, "BV1LIVE00003", None, true, true)
            .await
            .unwrap();
        assert_eq!(rep_res.new_bvid, "BV1LIVE00003");
        assert_eq!(rep_res.new_cid, 333);
        assert_eq!(rep_res.migrated_clips_count, 1);
        assert!(rep_res.clip_clamped);
        assert_eq!(rep_res.migrated_lyrics_drafts, 1);

        let replaced_item = db
            .get_local_playlist_item_by_id("pli_2")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(replaced_item.bvid, "BV1LIVE00003");
        assert_eq!(replaced_item.cid, 333);
        assert_eq!(replaced_item.custom_title.as_deref(), Some("珍贵剪辑曲目"));

        let new_clip = db
            .get_track_clip_exact("BV1LIVE00003", 333)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(new_clip.segments[0].end_ms, 150_000);
        let new_lyr = db.get_lyrics("BV1LIVE00003:333").await.unwrap().unwrap();
        assert_eq!(new_lyr.content, "[00:05.00]旧视频手写歌词");
        assert_eq!(new_lyr.offset_ms, 300);

        handle.abort();
    }
}
