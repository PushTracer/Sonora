mod access;
mod auth;
mod backup;
mod channels;
mod commands;
mod fav_sync;
mod metrics;
mod protocol;
mod themes;
mod updates;

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use auth::AuthManager;
use fav_sync::FavSyncService;
use metrics::PerfCollector;
use sonora_audio::{
    AudioCacheIndex, AudioCommand, AudioEngine, EbuR128Meter, EngineEvent, StreamResolver,
};
use sonora_bili::BiliClient;
use sonora_os::{
    apply_window_vibrancy, HotkeyAction, HotkeyManager, MediaControlAction, MediaControlsBridge,
};
use sonora_shared::{
    AudioCacheEntry, AudioQualityPref, LoudnessMode, PlaybackState, ResolvedAudioStream,
    SonoraError, SyncEvent, TrackClipSegment, TrackLoudnessInfo,
};
use sonora_store::{
    ArtworkService, CacheManager, CoverSize, CredentialStore, Database, OsKeychainStore,
};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::window::Color;
use tauri::{LogicalPosition, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use themes::ThemeManager;
use tokio::sync::broadcast;
use tracing::{info, warn};
use updates::UpdateService;

#[derive(Default)]
pub struct SearchCancelRegistry {
    next_id: AtomicU64,
    active: Mutex<HashMap<String, (u64, tokio::sync::watch::Sender<bool>)>>,
}

impl SearchCancelRegistry {
    pub fn begin(&self, scope: &str) -> (u64, tokio::sync::watch::Receiver<bool>) {
        let token_id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = tokio::sync::watch::channel(false);
        if let Ok(mut map) = self.active.lock() {
            if let Some((_, prev_tx)) = map.insert(scope.to_string(), (token_id, tx)) {
                let _ = prev_tx.send(true);
            }
        }
        (token_id, rx)
    }

    pub fn cancel(&self, scope: &str) {
        if let Ok(mut map) = self.active.lock() {
            if scope == "all" {
                for (_, (_, tx)) in map.drain() {
                    let _ = tx.send(true);
                }
            } else if let Some((_, tx)) = map.remove(scope) {
                let _ = tx.send(true);
            }
        }
    }

    pub fn finish(&self, scope: &str, token_id: u64) {
        if let Ok(mut map) = self.active.lock() {
            if map.get(scope).is_some_and(|(id, _)| *id == token_id) {
                map.remove(scope);
            }
        }
    }
}

pub struct AppState {
    pub db: Database,
    pub bili: BiliClient,
    pub audio: AudioEngine,
    pub cache: CacheManager,
    pub artwork: ArtworkService,
    pub keychain: Arc<dyn CredentialStore>,
    pub auth: AuthManager,
    pub fav_sync: FavSyncService,
    pub sync_tx: broadcast::Sender<SyncEvent>,
    pub perf: Arc<PerfCollector>,
    pub themes: ThemeManager,
    pub updates: UpdateService,
    pub search_cancel: Arc<SearchCancelRegistry>,
    _hotkeys: Mutex<Option<HotkeyManager>>,
}

struct DbAudioCacheIndex {
    db: Database,
    cache: CacheManager,
}

impl AudioCacheIndex for DbAudioCacheIndex {
    fn load_entry(
        &self,
        cache_key: &str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<AudioCacheEntry>, SonoraError>> + Send>> {
        let db = self.db.clone();
        let key = cache_key.to_string();
        Box::pin(async move { db.get_audio_cache_entry(&key).await })
    }

    fn save_entry(
        &self,
        entry: AudioCacheEntry,
    ) -> Pin<Box<dyn Future<Output = Result<(), SonoraError>> + Send>> {
        let db = self.db.clone();
        let cache = self.cache.clone();
        Box::pin(async move {
            db.upsert_audio_cache_entry(&entry).await?;
            cache.track_file(entry.file_path.into());
            Ok(())
        })
    }

    fn delete_entry(
        &self,
        cache_key: &str,
    ) -> Pin<Box<dyn Future<Output = Result<(), SonoraError>> + Send>> {
        let db = self.db.clone();
        let key = cache_key.to_string();
        Box::pin(async move { db.delete_audio_cache_entry(&key).await })
    }

    fn evict_lru(
        &self,
        max_bytes: u64,
        protected_keys: Vec<String>,
    ) -> Pin<Box<dyn Future<Output = Result<u64, SonoraError>> + Send>> {
        let db = self.db.clone();
        let cache = self.cache.clone();
        Box::pin(async move {
            let n = db
                .evict_audio_cache_lru_protected(max_bytes, &protected_keys)
                .await?;
            if n > 0 {
                cache.invalidate_stats();
            }
            Ok(n)
        })
    }
}

struct BiliStreamResolver {
    client: BiliClient,
    db: Database,
}

impl StreamResolver for BiliStreamResolver {
    fn listen(&self, track: sonora_shared::PlayableTrack, ts: i64, us: i64) {
        let db = self.db.clone();
        tauri::async_runtime::spawn(async move {
            if db.record_listen(&track, ts, us).await.is_err() {
                tracing::warn!("could not save playback duration")
            }
        });
    }
    fn local_file(
        &self,
        id: String,
        cid: i64,
    ) -> Pin<Box<dyn Future<Output = Option<std::fs::File>> + Send>> {
        let db = self.db.clone();
        Box::pin(async move {
            let (root, path) = db.audio_location(&id, cid).await.ok()??;
            let path = tokio::fs::canonicalize(path).await.ok()?;
            if !path.starts_with(root) {
                return None;
            }
            Some(tokio::fs::File::open(path).await.ok()?.into_std().await)
        })
    }
    fn resolve_parts(
        &self,
        bvid: String,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<sonora_shared::TrackPart>, SonoraError>> + Send>>
    {
        let client = self.client.clone();
        let db = self.db.clone();
        Box::pin(async move {
            let mut cached = db.get_track_parts(&bvid).await?;
            cached.retain(|p| p.cid > 0);
            if cached.first().is_some_and(|p| p.page_num == 1) {
                return Ok(cached);
            }
            if bvid.starts_with("local_") || bvid.starts_with("seg_") {
                return Err(SonoraError::NotFound(
                    "本地曲目或分轨信息缺失，请检查曲库后重试".into(),
                ));
            }
            let (track, parts) = client.get_video_view(&bvid).await?;
            if !parts.first().is_some_and(|p| p.cid > 0) {
                return Err(SonoraError::NotFound(format!("未找到可播放分 P {bvid}")));
            }
            let saved = parts.clone();
            tokio::spawn(async move {
                let _ = db.upsert_track(&track).await;
                let _ = db.replace_track_parts(&track.bvid, &saved).await;
            });
            Ok(parts)
        })
    }

    fn resolve(
        &self,
        bvid: String,
        cid: i64,
        pref: AudioQualityPref,
    ) -> Pin<Box<dyn Future<Output = Result<ResolvedAudioStream, SonoraError>> + Send>> {
        let client = self.client.clone();
        let db = self.db.clone();
        Box::pin(async move {
            let resolved_cid = if cid > 0 {
                cid
            } else if let Some(first) = db
                .get_track_parts(&bvid)
                .await
                .ok()
                .and_then(|p| p.into_iter().next())
            {
                first.cid
            } else {
                let (track, parts) = client.get_video_view(&bvid).await?;
                let first_cid = parts
                    .first()
                    .map(|p| p.cid)
                    .ok_or_else(|| SonoraError::NotFound(format!("no parts found for {bvid}")))?;
                let db_bg = db.clone();
                tokio::spawn(async move {
                    let _ = db_bg.upsert_track(&track).await;
                    let _ = db_bg.replace_track_parts(&track.bvid, &parts).await;
                });
                first_cid
            };
            client
                .get_playurl(
                    sonora_store::db::studio::source_bv(&bvid),
                    resolved_cid,
                    pref,
                )
                .await
        })
    }

    fn load_clip(
        &self,
        bvid: String,
        cid: i64,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Vec<TrackClipSegment>>, SonoraError>> + Send>>
    {
        let db = self.db.clone();
        Box::pin(async move {
            let clip = db.get_track_clip(&bvid, cid).await?;
            Ok(Some(clip.map(|c| c.segments).unwrap_or_default()))
        })
    }

    fn load_loudness(
        &self,
        track_key: String,
        album_key: String,
        mode: LoudnessMode,
    ) -> Pin<Box<dyn Future<Output = Result<Option<(Option<f32>, f32)>, SonoraError>> + Send>> {
        let db = self.db.clone();
        Box::pin(async move {
            if mode == LoudnessMode::Album {
                let entries = db.list_album_loudness(&album_key).await?;
                if !entries.is_empty() {
                    let hists: Vec<&str> = entries
                        .iter()
                        .map(|e| e.block_histogram_json.as_str())
                        .collect();
                    let album_lufs =
                        EbuR128Meter::integrated_lufs_from_histograms(&hists).map(|v| v as f32);
                    let peak = entries
                        .iter()
                        .find(|e| e.track_key == track_key)
                        .map(|e| e.true_peak_linear)
                        .unwrap_or_else(|| {
                            entries
                                .iter()
                                .map(|e| e.true_peak_linear)
                                .fold(0.0_f32, f32::max)
                        });
                    if album_lufs.is_some() {
                        return Ok(Some((album_lufs, peak)));
                    }
                }
            }
            let entry = db.get_track_loudness(&track_key).await?;
            Ok(entry.map(|e| (e.integrated_lufs, e.true_peak_linear)))
        })
    }

    fn save_loudness(
        &self,
        info: TrackLoudnessInfo,
    ) -> Pin<Box<dyn Future<Output = Result<(), SonoraError>> + Send>> {
        let db = self.db.clone();
        Box::pin(async move { db.upsert_track_loudness(&info).await })
    }
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub async fn persist_playback_session(db: &Database, audio: &AudioEngine) {
    let session = audio.persisted_session_snapshot().await;
    if let Err(e) = db.save_playback_session(&session, now_secs()).await {
        warn!("failed to persist playback session: {e}");
    }
}

pub async fn restore_playback_session(db: &Database, audio: &AudioEngine) -> bool {
    let Ok(Some(mut session)) = db.get_playback_session().await else {
        return false;
    };
    if session.items.is_empty() {
        return false;
    }
    // Refresh persisted tracks with latest SQLite clip definitions before restoring (L06).
    for item in &mut session.items {
        if let Ok(Some(clip)) = db.get_track_clip(&item.bvid, item.cid).await {
            item.clip_segments = clip.segments;
        }
    }
    audio
        .send_command(AudioCommand::RestoreSession(session))
        .await
        .is_ok()
}

fn schedule_idle_trim(perf: Arc<PerfCollector>) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(350)).await;
        let _ = tokio::task::spawn_blocking(move || perf.trim_idle_webview_memory()).await;
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                "info,sonora_bili=info,sonora_store=info,sonora_audio=info".into()
            }),
        )
        .init();

    tauri::Builder::default()
        .manage(channels::Subscriptions::default())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(commands::install::Pending::default())
        .plugin(
            tauri::plugin::Builder::<tauri::Wry>::new("sonora-context-menu")
                .js_init_script_on_all_frames(include_str!("context-menu.js"))
                .on_webview_ready(|webview| {
                    #[cfg(windows)]
                    if let Err(e) = webview.with_webview(|view| {
                        // SAFETY: Tauri invokes this closure on the WebView2 UI thread.
                        // No COM interface escapes this callback.
                        let result = unsafe {
                            view.controller()
                                .CoreWebView2()
                                .and_then(|core| core.Settings())
                                .and_then(|settings| {
                                    settings.SetAreDefaultContextMenusEnabled(false)
                                })
                        };
                        if let Err(e) = result {
                            warn!("could not disable native context menus: {e}");
                        }
                    }) {
                        warn!("WebView2 settings unavailable: {e}");
                    }
                    #[cfg(not(windows))]
                    let _ = webview;
                })
                .build(),
        )
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.show();
                let _ = win.set_focus();
            }
        }))
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_denylist(&["tray-menu", "perf-monitor"])
                .build(),
        )
        .register_asynchronous_uri_scheme_protocol("sonora-img", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            let uri = request.uri().to_string();
            tauri::async_runtime::spawn(async move {
                let state = app.state::<AppState>();
                let resp = protocol::handle_sonora_img_async(&state.artwork, &state.db, &uri).await;
                responder.respond(resp);
            });
        })
        .setup(|app| {
            let data_dir = app
                .path()
                .app_data_dir()
                .map_err(|e| format!("failed to resolve app data dir: {e}"))?;
            let db_path = data_dir.join("sonora.db");
            let cache_dir = data_dir.join("cache");

            let db = tauri::async_runtime::block_on(Database::open(&db_path))
                .map_err(|e| format!("failed to open SQLite DB: {e}"))?;
            let _ = tauri::async_runtime::block_on(db.ensure_default_library(now_secs()));
            let _ = tauri::async_runtime::block_on(db.ensure_default_theme_source(now_secs()));
            let themes = ThemeManager::new(data_dir.join("themes"))
                .map_err(|e| format!("failed to init theme manager: {e}"))?;
            let cache = CacheManager::new(&cache_dir)
                .map_err(|e| format!("failed to init cache manager: {e}"))?;
            let artwork = ArtworkService::new(cache.clone())
                .map_err(|e| format!("failed to init artwork service: {e}"))?;
            let bili =
                BiliClient::new().map_err(|e| format!("failed to init Bilibili client: {e}"))?;
            let initial_settings =
                tauri::async_runtime::block_on(db.get_settings()).unwrap_or_default();

            let resolver: Arc<dyn StreamResolver> = Arc::new(BiliStreamResolver {
                client: bili.clone(),
                db: db.clone(),
            });
            let cache_index: Arc<dyn AudioCacheIndex> = Arc::new(DbAudioCacheIndex {
                db: db.clone(),
                cache: cache.clone(),
            });
            let runtime_handle = tauri::async_runtime::handle().inner().clone();
            let audio = AudioEngine::new_with_cache(
                cache.audio_dir().to_path_buf(),
                Some(cache_index),
                resolver,
                initial_settings.clone(),
                runtime_handle,
            );
            let restored = tauri::async_runtime::block_on(restore_playback_session(&db, &audio));
            if restored {
                info!("restored persisted playback queue session (paused by default)");
            }
            let perf = Arc::new(PerfCollector::new());
            let keychain: Arc<dyn CredentialStore> = Arc::new(OsKeychainStore::default());
            let (sync_tx, _) = broadcast::channel(128);
            let updates = tauri::async_runtime::block_on(UpdateService::new_production(
                db.clone(),
                sync_tx.clone(),
            ))
            .map_err(|e| format!("failed to init update service: {e}"))?;

            // Hydrate local account lifecycle state from SQLite + OS Keychain (never exposed to JS).
            let auth = tauri::async_runtime::block_on(AuthManager::new_and_hydrate(
                db.clone(),
                bili.clone(),
                keychain.clone(),
                Some(artwork.clone()),
                sync_tx.clone(),
            ));
            let fav_sync =
                FavSyncService::new(db.clone(), bili.clone(), auth.clone(), sync_tx.clone());
            info!(
                "hydrated auth session state: {:?}",
                tauri::async_runtime::block_on(auth.get_session()).state
            );

            // Register global media hotkeys (`MediaPlayPause`, `MediaTrackNext`, `MediaTrackPrevious`, `Ctrl+Alt+Space`).
            let audio_for_hk = audio.clone();
            let app_handle_hk = app.handle().clone();
            let hotkeys = HotkeyManager::register_defaults(move |action| match action {
                HotkeyAction::PlayPause => {
                    let eng = audio_for_hk.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = eng.send_command(AudioCommand::TogglePause).await;
                    });
                }
                HotkeyAction::NextTrack => {
                    let eng = audio_for_hk.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = eng.send_command(AudioCommand::Next).await;
                    });
                }
                HotkeyAction::PreviousTrack => {
                    let eng = audio_for_hk.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = eng.send_command(AudioCommand::Prev).await;
                    });
                }
                HotkeyAction::ToggleWindow => {
                    if let Some(win) = app_handle_hk.get_webview_window("main") {
                        let visible = win.is_visible().unwrap_or(true);
                        if visible {
                            let _ = win.hide();
                            audio_for_hk.set_ui_visible(false);
                            let perf = app_handle_hk.state::<AppState>().perf.clone();
                            schedule_idle_trim(perf);
                        } else {
                            let _ = win.show();
                            let _ = win.set_focus();
                            audio_for_hk.set_ui_visible(true);
                        }
                    }
                }
            });

            let updates_sched = updates.clone();
            let auth_bg = auth.clone();
            let fav_sync_bg = fav_sync.clone();
            let state = AppState {
                db: db.clone(),
                bili: bili.clone(),
                audio: audio.clone(),
                cache: cache.clone(),
                artwork: artwork.clone(),
                keychain,
                auth,
                fav_sync,
                sync_tx: sync_tx.clone(),
                perf: perf.clone(),
                themes,
                updates,
                search_cancel: Arc::new(SearchCancelRegistry::default()),
                _hotkeys: Mutex::new(Some(hotkeys)),
            };
            app.manage(state);

            // Webviews may invoke commands immediately, even while setup is still running.
            // Build the configured main window only after AppState is available to every IPC.
            let main_config = app
                .config()
                .app
                .windows
                .iter()
                .find(|window| window.label == "main")
                .ok_or("missing main window configuration")?;
            let window = WebviewWindowBuilder::from_config(app, main_config)?.build()?;

            // Apply native Mica / Acrylic / NSVisualEffectView material & attach SMTC.
            let media_controls = {
                if let Err(e) = apply_window_vibrancy(&window) {
                    warn!("window vibrancy unavailable: {e}");
                }
                let audio_for_smtc = audio.clone();
                match MediaControlsBridge::attach(&window, move |action| {
                    let eng = audio_for_smtc.clone();
                    tauri::async_runtime::spawn(async move {
                        let cmd = match action {
                            MediaControlAction::Play => AudioCommand::Resume,
                            MediaControlAction::Pause => AudioCommand::Pause,
                            MediaControlAction::Toggle => AudioCommand::TogglePause,
                            MediaControlAction::Next => AudioCommand::Next,
                            MediaControlAction::Previous => AudioCommand::Prev,
                            MediaControlAction::Stop => AudioCommand::Stop,
                            MediaControlAction::SeekMs(ms) => AudioCommand::Seek(ms),
                        };
                        let _ = eng.send_command(cmd).await;
                    });
                }) {
                    Ok(mc) => Arc::new(Mutex::new(mc)),
                    Err(e) => {
                        warn!("SMTC setup skipped: {e}");
                        Arc::new(Mutex::new(MediaControlsBridge::disabled()))
                    }
                }
            };

            if !media_controls.lock().is_ok_and(|m| m.is_active()) {
                if let Ok(mut manager) = app.state::<AppState>()._hotkeys.lock() {
                    if let Some(keys) = manager.as_mut() {
                        keys.enable_media_fallback();
                    }
                }
            }

            // Forward AudioEngine events to UI SyncEvent channel, SQLite play_history, and OS SMTC.
            let mut engine_rx = audio.subscribe_events();
            let sync_tx_ev = sync_tx.clone();
            let db_ev = db.clone();
            let cache_ev = cache.clone();
            let artwork_ev = artwork.clone();
            let mc_ev = media_controls.clone();
            let audio_ev = audio.clone();
            let perf_ev = perf.clone();
            let active_track_seq = Arc::new(std::sync::atomic::AtomicU64::new(0));

            tauri::async_runtime::spawn(async move {
                let mut last_smtc_track_key: Option<String> = None;
                loop {
                    match engine_rx.recv().await {
                        Ok(EngineEvent::SnapshotChanged(snap)) => {
                            // Invalidate any in-flight slow cover writeback whenever track identity
                            // changes or playback stops/errors (A05).
                            let invalidate_cover =
                                matches!(snap.state, PlaybackState::Idle | PlaybackState::Error)
                                    || snap.track_key != last_smtc_track_key;
                            if invalidate_cover {
                                active_track_seq.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                                last_smtc_track_key = snap.track_key.clone();
                            }
                            if let Ok(mut mc) = mc_ev.lock() {
                                mc.sync_snapshot(&snap);
                            }
                            if matches!(
                                snap.state,
                                PlaybackState::Paused
                                    | PlaybackState::Idle
                                    | PlaybackState::Playing
                            ) {
                                let db_p = db_ev.clone();
                                let audio_p = audio_ev.clone();
                                tauri::async_runtime::spawn(async move {
                                    persist_playback_session(&db_p, &audio_p).await;
                                });
                            }
                            let _ = sync_tx_ev.send(SyncEvent::PlaybackChanged { snapshot: snap });
                        }
                        Ok(EngineEvent::QueueChanged(queue)) => {
                            let db_p = db_ev.clone();
                            let audio_p = audio_ev.clone();
                            tauri::async_runtime::spawn(async move {
                                persist_playback_session(&db_p, &audio_p).await;
                            });
                            let _ = sync_tx_ev.send(SyncEvent::QueueChanged { queue });
                        }
                        Ok(EngineEvent::DeviceStatusChanged(status)) => {
                            let _ = sync_tx_ev.send(SyncEvent::DeviceStatusChanged { status });
                        }
                        Ok(EngineEvent::TrackStarted(track)) => {
                            // Stamp track instance so slow cover downloads from previous tracks NEVER
                            // overwrite SMTC metadata of the newly playing track (A01/A05).
                            let my_seq = active_track_seq
                                .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
                                + 1;
                            last_smtc_track_key = Some(format!("{}:{}", track.bvid, track.cid));
                            // Update SMTC title/artist/duration immediately before waiting for cover I/O.
                            if let Ok(mut mc) = mc_ev.lock() {
                                mc.update_metadata(
                                    &track.title,
                                    &track.owner_name,
                                    None,
                                    (track.duration_sec.max(0) as u64) * 1000,
                                );
                            }

                            let db_bg = db_ev.clone();
                            let cache_bg = cache_ev.clone();
                            let artwork_bg = artwork_ev.clone();
                            let mc_bg = mc_ev.clone();
                            let audio_bg = audio_ev.clone();
                            let perf_bg = perf_ev.clone();
                            let seq_guard = active_track_seq.clone();
                            let palette_tx = sync_tx_ev.clone();
                            tauri::async_runtime::spawn(async move {
                                let _ = db_bg
                                    .add_play_history(
                                        &track.bvid,
                                        track.cid,
                                        &track.title,
                                        &track.owner_name,
                                        track.cover_hash.as_deref(),
                                        now_secs(),
                                    )
                                    .await;
                                if let Ok(Some(cached)) = db_bg.get_track_by_bvid(&track.bvid).await
                                {
                                    if seq_guard.load(Ordering::Acquire) == my_seq {
                                        let _ = palette_tx.send(SyncEvent::PaletteChanged {
                                            bvid: track.bvid.clone(),
                                            cid: track.cid,
                                            palette: cached.palette,
                                        });
                                    }
                                }
                                let mut cover_uri: Option<String> = None;
                                if !track.cover_url.is_empty() {
                                    if seq_guard.load(std::sync::atomic::Ordering::Acquire)
                                        != my_seq
                                    {
                                        return;
                                    }
                                    if let Ok((hash, _, palette)) = artwork_bg
                                        .fetch_or_get_cover(&track.cover_url, CoverSize::Large800)
                                        .await
                                    {
                                        if let Some(p) = palette {
                                            if seq_guard.load(Ordering::Acquire) == my_seq {
                                                let _ =
                                                    palette_tx.send(SyncEvent::PaletteChanged {
                                                        bvid: track.bvid.clone(),
                                                        cid: track.cid,
                                                        palette: Some(p.clone()),
                                                    });
                                            }
                                            let _ = db_bg
                                                .update_track_palette(&track.bvid, &hash, &p)
                                                .await;
                                        }
                                        let p = cache_bg.cover_path(&hash, CoverSize::Thumb256);
                                        if p.exists() {
                                            cover_uri = Some(format!(
                                                "file:///{}",
                                                p.to_string_lossy().replace('\\', "/")
                                            ));
                                        }
                                    }
                                }
                                // Verify track instance is STILL active before writing cover back to SMTC.
                                if seq_guard.load(std::sync::atomic::Ordering::Acquire) != my_seq {
                                    return;
                                }
                                if cover_uri.is_some() {
                                    if let Ok(mut mc) = mc_bg.lock() {
                                        mc.update_metadata(
                                            &track.title,
                                            &track.owner_name,
                                            cover_uri.as_deref(),
                                            (track.duration_sec.max(0) as u64) * 1000,
                                        );
                                    }
                                }
                                if !audio_bg.is_ui_visible() {
                                    tokio::time::sleep(Duration::from_millis(600)).await;
                                    if !audio_bg.is_ui_visible() {
                                        let _ = tokio::task::spawn_blocking(move || {
                                            perf_bg.trim_idle_webview_memory()
                                        })
                                        .await;
                                    }
                                }
                            });
                        }
                        Ok(EngineEvent::QualityFallback {
                            track_key,
                            codec_label,
                        }) => {
                            let _ = sync_tx_ev.send(SyncEvent::QualityFallback {
                                track_key,
                                codec_label,
                            });
                        }
                        Ok(EngineEvent::Error(msg)) => {
                            let _ = sync_tx_ev.send(SyncEvent::Notice {
                                level: "error".into(),
                                message: msg,
                            });
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            });

            // Hidden frameless Liquid Glass tray popup window (replaces ugly native Win32 menu).
            // Use transparent dark background + no native shadow/vibrancy to prevent first-open white flash.
            let _tray_win = WebviewWindowBuilder::new(
                app,
                "tray-menu",
                WebviewUrl::App("index.html#tray".into()),
            )
            .title("Sonora Tray")
            .inner_size(276.0, 296.0)
            .decorations(false)
            .transparent(true)
            .background_color(Color(0, 0, 0, 0))
            .shadow(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .resizable(false)
            .visible(false)
            .build()?;

            if initial_settings.perf_monitor_enabled {
                let _perf_win = WebviewWindowBuilder::new(
                    app,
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
                .build()?;
            }

            let mut tray_builder =
                TrayIconBuilder::new()
                    .tooltip("Sonora")
                    .on_tray_icon_event(|tray, event| {
                        if let TrayIconEvent::Click {
                            button,
                            button_state: MouseButtonState::Up,
                            position,
                            ..
                        } = event
                        {
                            let handle = tray.app_handle();
                            match button {
                                MouseButton::Left => {
                                    if let Some(tw) = handle.get_webview_window("tray-menu") {
                                        let _ = tw.hide();
                                    }
                                    if let Some(win) = handle.get_webview_window("main") {
                                        let _ = win.show();
                                        let _ = win.unminimize();
                                        let _ = win.set_focus();
                                        handle.state::<AppState>().audio.set_ui_visible(true);
                                    }
                                }
                                MouseButton::Right => {
                                    if let Some(tw) = handle.get_webview_window("tray-menu") {
                                        let popup_w = 276.0_f64;
                                        let popup_h = 296.0_f64;
                                        let monitor = tw
                                            .monitor_from_point(position.x, position.y)
                                            .ok()
                                            .flatten()
                                            .or_else(|| tw.primary_monitor().ok().flatten());
                                        let scale = monitor
                                            .as_ref()
                                            .map(|m| m.scale_factor())
                                            .unwrap_or_else(|| tw.scale_factor().unwrap_or(1.0));
                                        let click_x = position.x / scale;
                                        let click_y = position.y / scale;
                                        let mut target_x = click_x - popup_w * 0.5;
                                        let mut target_y = click_y - popup_h - 10.0;

                                        if let Some(mon) = monitor {
                                            let m_pos = mon.position().to_logical::<f64>(scale);
                                            let m_size = mon.size().to_logical::<f64>(scale);
                                            target_x = target_x.clamp(
                                                m_pos.x + 8.0,
                                                m_pos.x + m_size.width - popup_w - 8.0,
                                            );
                                            target_y = target_y.clamp(
                                                m_pos.y + 8.0,
                                                m_pos.y + m_size.height - popup_h - 8.0,
                                            );
                                        }

                                        let _ = tw
                                            .set_position(LogicalPosition::new(target_x, target_y));
                                        let _ = tw.show();
                                        let _ = tw.set_focus();
                                    }
                                }
                                _ => {}
                            }
                        }
                    });

            if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }
            // AppIndicator exposes menu events instead of TrayIconEvent::Click.
            #[cfg(target_os = "linux")]
            {
                let lyrics_item = tauri::menu::MenuItem::with_id(
                    app,
                    "lyrics",
                    "显示桌面歌词",
                    true,
                    None::<&str>,
                )?;
                app.manage(lyrics_item.clone());
                let menu = tauri::menu::MenuBuilder::new(app)
                    .item(&lyrics_item)
                    .text("show", "打开 Sonora")
                    .text("quit", "退出")
                    .build()?;
                tray_builder = tray_builder
                    .menu(&menu)
                    .on_menu_event(|handle, event| match event.id().as_ref() {
                        "show" => commands::window_show_main(handle.clone()),
                        "lyrics" => {
                            let _ = handle
                                .state::<AppState>()
                                .sync_tx
                                .send(SyncEvent::ToggleDesktopLyrics);
                        }
                        "quit" => {
                            tauri::async_runtime::spawn(commands::app_quit(handle.clone()));
                        }
                        _ => {}
                    });
            }
            let _ = tray_builder.build(app)?;

            // Start the single host-level update scheduler (non-blocking, independent of login/themes).
            updates_sched.start_scheduler();

            // Periodic playback position checkpoint (every 3s while Playing) so unexpected exits recover progress (L06).
            {
                let db_ckpt = db.clone();
                let audio_ckpt = app.state::<AppState>().audio.clone();
                tauri::async_runtime::spawn(async move {
                    let mut interval = tokio::time::interval(Duration::from_secs(3));
                    let mut last_saved_pos: Option<u64> = None;
                    loop {
                        interval.tick().await;
                        let (pos_ms, _, state_u8) = audio_ckpt.live_tick();
                        if state_u8 == PlaybackState::Playing.to_u8()
                            && last_saved_pos != Some(pos_ms)
                        {
                            last_saved_pos = Some(pos_ms);
                            let snap = audio_ckpt.snapshot().await;
                            if snap.state == PlaybackState::Playing {
                                if let Some(track) = snap.current_track {
                                    if let Err(e) = db_ckpt
                                        .checkpoint_position(
                                            &track.bvid,
                                            track.cid,
                                            snap.position_ms,
                                            now_secs(),
                                        )
                                        .await
                                    {
                                        warn!("position checkpoint failed: {e}");
                                    }
                                }
                            }
                        }
                    }
                });
            }

            // Non-blocking background buvid init + session / cookie refresh verification + LRU cache reconcile.
            tauri::async_runtime::spawn(async move {
                let _ = cache.evict_covers_lru(initial_settings.cover_cache_limit_bytes);
                let _ = db
                    .reconcile_audio_cache(
                        cache.audio_dir(),
                        initial_settings.audio_cache_limit_bytes,
                        &[],
                    )
                    .await;
                if let Err(e) = bili.init_buvid().await {
                    warn!("buvid init skipped: {e}");
                }
                let snap = auth_bg.verify_session().await;
                if snap.state == sonora_shared::AuthLifecycleState::Verified {
                    let _ = fav_sync_bg.ensure_remote_default_folder().await;
                }
            });

            Ok(())
        })
        .on_window_event({
            let main_minimized = Arc::new(AtomicBool::new(false));
            move |window, event| match event {
                WindowEvent::Destroyed if matches!(window.label(), "mini" | "lyrics") => {
                    window
                        .state::<channels::Subscriptions>()
                        .close_window(window.label());
                    commands::floating::announce(window.app_handle(), window.label(), false);
                }
                WindowEvent::Focused(false) if window.label() == "tray-menu" => {
                    let _ = window.hide();
                }
                WindowEvent::Resized(size) if window.label() == "main" => {
                    let is_min = window.is_minimized().unwrap_or(false)
                        || (size.width == 0 && size.height == 0);
                    let was_min = main_minimized.swap(is_min, Ordering::AcqRel);
                    let state = window.state::<AppState>();
                    if is_min && !was_min {
                        state.audio.set_ui_visible(false);
                        schedule_idle_trim(state.perf.clone());
                    } else if !is_min && was_min {
                        state.audio.set_ui_visible(true);
                    }
                }
                WindowEvent::CloseRequested { api, .. } if window.label() == "main" => {
                    api.prevent_close();
                    let state = window.state::<AppState>();
                    let db = state.db.clone();
                    let audio = state.audio.clone();
                    let perf = state.perf.clone();
                    let app = window.app_handle().clone();
                    audio.set_ui_visible(false);
                    let _ = window.hide();
                    tauri::async_runtime::spawn(async move {
                        if db
                            .get_settings()
                            .await
                            .map(|s| s.close_to_tray)
                            .unwrap_or(true)
                        {
                            schedule_idle_trim(perf);
                        } else {
                            let _ = tokio::time::timeout(
                                Duration::from_secs(2),
                                persist_playback_session(&db, &audio),
                            )
                            .await;
                            app.exit(0);
                        }
                    });
                }
                _ => {}
            }
        })
        .invoke_handler(access::guard(tauri::generate_handler![
            backup::backup_export,
            backup::backup_preview,
            backup::backup_import,
            commands::ping,
            commands::auth_qr_generate,
            commands::auth_qr_poll,
            commands::auth_qr_cancel,
            commands::auth_get_account,
            commands::auth_get_session,
            commands::auth_verify_session,
            commands::auth_logout,
            commands::fav_get_favorite_state,
            commands::fav_set_sync_remote_on_heart,
            commands::fav_toggle_heart,
            commands::fav_toggle_remote_default,
            commands::fav_list_folders,
            commands::fav_fetch_remote_folders,
            commands::fav_preview_remote_folder,
            commands::fav_preview_remote_folder_page,
            commands::fav_sync_now,
            commands::fav_sync_folder_incremental,
            commands::fav_sync_get_checkpoint,
            commands::fav_sync_apply_preview,
            commands::fav_sync_discard_checkpoint,
            commands::fav_get_folder_tracks,
            commands::fav_create_folder,
            commands::fav_edit_folder,
            commands::fav_delete_folder,
            commands::fav_deal_track,
            commands::playlist_set_sync_link,
            commands::playlist_get_sync_link,
            commands::library_scan_invalid_tracks,
            commands::library_preview_replace_track,
            commands::library_replace_track,
            commands::undo_replacement,
            commands::playlist_list,
            commands::playlist_create,
            commands::playlist_get_items,
            commands::playlist_add_items,
            commands::playlist_import_items,
            commands::playlist_remove_item,
            commands::playlist_remove_items_batch,
            commands::playlist_remove_items_by_ids,
            commands::playlist_restore_items,
            commands::playlist_update_item_metadata,
            commands::library_upload_custom_cover,
            commands::library_batch_update_tags,
            commands::library_list_tags,
            commands::library_detect_duplicates,
            commands::library_merge_duplicates,
            commands::smart_playlist_list,
            commands::smart_playlist_create,
            commands::smart_playlist_update,
            commands::smart_playlist_delete,
            commands::smart_playlist_get_items,
            commands::smart_playlist_preview,
            commands::library_search_local,
            commands::playlist_rename,
            commands::playlist_reorder,
            commands::playlist_delete,
            commands::player_play_track,
            commands::player_play_queue,
            commands::player_jump_queue,
            commands::player_reorder_queue,
            commands::player_remove_queue_item,
            commands::player_play_next,
            commands::player_clear_queue,
            commands::player_toggle_pause,
            commands::player_resume,
            commands::player_next,
            commands::player_prev,
            commands::player_retry,
            commands::player_set_skip_on_error,
            commands::floating::configure_hotkeys,
            commands::floating::configure_floating,
            commands::floating::desktop_lyrics_visible,
            commands::floating::current_desktop_lyrics,
            commands::player_seek,
            commands::player_practice_loop,
            commands::player_sleep_timer,
            commands::player_set_volume,
            commands::player_set_mute,
            commands::player_set_mode,
            commands::player_set_quality_pref,
            commands::player_set_eq,
            commands::player_set_loudness_norm,
            commands::player_set_loudness_config,
            commands::player_list_output_devices,
            commands::player_get_device_status,
            commands::player_set_output_device,
            commands::player_set_crossfade,
            commands::player_set_clip_bypass,
            commands::track_clip_get,
            commands::track_clip_save,
            commands::split_album,
            commands::media::scan_audio,
            commands::media::listening_report,
            commands::media::offline_choices,
            commands::media::link_offline,
            commands::album_marks,
            commands::track_clip_delete,
            commands::track_clip_list_bvids,
            commands::player_get_snapshot,
            commands::player_get_queue,
            commands::player_probe_quality,
            commands::history::play_history_list,
            commands::history::history_page,
            commands::history::history_delete,
            commands::search_bili,
            commands::search_cancel,
            commands::resolve_bili_input,
            commands::resolve_bili_video,
            commands::video_get_parts,
            commands::lyrics::lyrics_preferences,
            commands::lyrics_get,
            commands::lyrics_preview_refresh,
            commands::lyrics_search_candidates,
            commands::lyrics_select_candidate,
            commands::lyrics_set_offset,
            commands::lyrics_import_lrc,
            commands::lyrics_list_revisions,
            commands::lyrics_restore_revision,
            commands::settings_get_all,
            commands::settings_update,
            commands::cache_get_stats,
            commands::cache_clear,
            commands::ui_set_visibility,
            commands::window_show_main,
            commands::window_hide_tray_menu,
            commands::app_quit,
            commands::perf_get_metrics,
            commands::perf_monitor_enabled,
            commands::perf_monitor_set_open,
            commands::theme_list_installed,
            commands::theme_get_active,
            commands::theme_apply,
            commands::theme_save_custom,
            commands::theme_delete,
            commands::theme_export_json,
            commands::theme_import_json,
            commands::theme_open_folder,
            commands::theme_sources_list,
            commands::theme_source_add,
            commands::theme_source_toggle,
            commands::theme_source_remove,
            commands::theme_catalog_fetch,
            commands::theme_install_from_url,
            commands::theme_rollback,
            commands::update_get_status,
            commands::install::update_supported,
            commands::install::update_prepare,
            commands::install::update_finish,
            commands::update_set_enabled,
            commands::update_check_now,
            commands::update_dismiss_prompt,
            commands::update_open_release_page,
            channels::subscribe_playback_tick,
            channels::subscribe_spectrum,
            channels::subscribe_sync_events,
            channels::unsubscribe_stream,
            channels::stream_ack,
        ]))
        .run(tauri::generate_context!())
        .expect("error while running Sonora desktop application");
}

#[cfg(test)]
mod tests {
    use super::*;
    use sonora_audio::{
        ChunkedHttpSource, ChunkedHttpSourceConfig, DecodeStatus, DecoderBackend, SymphoniaDecoder,
    };

    #[test]
    #[ignore]
    fn live_bilibili_playurl_and_symphonia_decode() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (stream, total_len, sample_rate, channels, bit_depth, decoded_frames) =
            rt.block_on(async {
                let client = BiliClient::new().expect("create client");
                let _ = client.init_buvid().await;
                let (track, parts) = client
                    .get_video_view("BV1GJ411x7h7")
                    .await
                    .expect("get_video_view failed");
                assert!(!parts.is_empty(), "video has no parts");
                let cid = parts[0].cid;
                println!("Track: {} (bvid={}, cid={})", track.title, track.bvid, cid);

                let stream = client
                    .get_playurl(&track.bvid, cid, AudioQualityPref::AutoMax)
                    .await
                    .expect("get_playurl failed");
                println!(
                    "Resolved stream: codec_id={} label={} bitrate={}kbps host={} mirrors={}",
                    stream.quality.codec_id,
                    stream.quality.codec_label,
                    stream.quality.bitrate_kbps,
                    stream.quality.cdn_host,
                    stream.urls.len()
                );

                let cache_dir = std::env::temp_dir().join("sonora_live_decode_test");
                let handle = tokio::runtime::Handle::current();
                let urls = stream.urls.clone();
                let (total_len, sample_rate, channels, bit_depth, decoded_frames) =
                    tokio::task::spawn_blocking(move || {
                        let source = ChunkedHttpSource::open(
                            handle,
                            ChunkedHttpSourceConfig::simple(
                                "live_test".into(),
                                cache_dir.clone(),
                                urls,
                                None,
                                None,
                            ),
                        )
                        .expect("ChunkedHttpSource::open failed");
                        let total_len = source.total_len();
                        let buffered = source.buffered_bytes_handle();
                        let seekable = source.seekable_handle();
                        let mut decoder = SymphoniaDecoder::open_with_seekable_flag(
                            Box::new(source),
                            Some("m4s"),
                            Some(seekable),
                        )
                        .expect("SymphoniaDecoder::open_with_seekable_flag failed");
                        let buffered_after_open =
                            buffered.load(std::sync::atomic::Ordering::Relaxed);
                        println!(
                            "Instant open check: buffered_after_open={} bytes / total_len={} bytes",
                            buffered_after_open, total_len
                        );
                        let sr = decoder.sample_rate();
                        let ch = decoder.channels();
                        let bd = decoder.bit_depth();
                        let mut buf = Vec::new();
                        decoder
                            .seek_ms(51_000)
                            .expect("immediate seek to 51s after open failed");
                        let mut seek_init_frames = 0usize;
                        if let DecodeStatus::Frames(n) = decoder
                            .decode_stereo_f32(&mut buf)
                            .expect("decode after immediate 51s seek failed")
                        {
                            seek_init_frames = n;
                        }
                        assert!(seek_init_frames > 0);
                        println!("Immediate 51s seek OK: frames={seek_init_frames}");
                        decoder
                            .seek_ms(0)
                            .expect("seek back to 0ms after 51s failed");
                        let mut total_frames = 0usize;
                        for _ in 0..8 {
                            match decoder.decode_stereo_f32(&mut buf).expect("decode failed") {
                                DecodeStatus::Frames(n) => total_frames += n,
                                DecodeStatus::Eof => break,
                            }
                        }
                        decoder.seek_ms(10_000).expect("seek forward to 10s failed");
                        let mut seek_fwd_frames = 0usize;
                        if let DecodeStatus::Frames(n) = decoder
                            .decode_stereo_f32(&mut buf)
                            .expect("decode after 10s seek failed")
                        {
                            seek_fwd_frames = n;
                        }
                        decoder.seek_ms(0).expect("seek back to 0ms failed");
                        let mut seek_zero_frames = 0usize;
                        if let DecodeStatus::Frames(n) = decoder
                            .decode_stereo_f32(&mut buf)
                            .expect("decode after 0ms seek failed")
                        {
                            seek_zero_frames = n;
                        }
                        println!(
                            "Seek check OK: fwd_10s_frames={}, back_0ms_frames={}",
                            seek_fwd_frames, seek_zero_frames
                        );
                        assert!(seek_fwd_frames > 0);
                        assert!(seek_zero_frames > 0);
                        let _ = std::fs::remove_dir_all(cache_dir);
                        (total_len, sr, ch, bd, total_frames)
                    })
                    .await
                    .unwrap();

                (
                    stream,
                    total_len,
                    sample_rate,
                    channels,
                    bit_depth,
                    decoded_frames,
                )
            });

        assert!(total_len > 0);
        assert!(decoded_frames > 0);
        assert!(
            stream.duration_ms > 0,
            "expected playurl timelength duration_ms > 0"
        );
        println!(
            "LIVE DECODE OK: codec={} ({}), duration_ms={}, total_bytes={}, sample_rate={}Hz, channels={}, bit_depth={:?}, decoded_frames={}",
            stream.quality.codec_label,
            stream.quality.codec_id,
            stream.duration_ms,
            total_len,
            sample_rate,
            channels,
            bit_depth,
            decoded_frames
        );
    }

    #[tokio::test]
    async fn a04_bili_resolver_loudness_track_and_album_modes() {
        let db = Database::open_in_memory().await.unwrap();
        let bili = BiliClient::new().unwrap();
        let resolver = BiliStreamResolver {
            client: bili,
            db: db.clone(),
        };

        let p1 = TrackLoudnessInfo {
            track_key: "BV1HOSTALBUM:1".into(),
            album_key: "BV1HOSTALBUM".into(),
            integrated_lufs: Some(-14.0),
            true_peak_dbtp: -1.5,
            true_peak_linear: 0.841,
            loudness_range_lu: 4.0,
            block_histogram_json: "[[560,50]]".into(),
            updated_at: 100,
        };
        let p2 = TrackLoudnessInfo {
            track_key: "BV1HOSTALBUM:2".into(),
            album_key: "BV1HOSTALBUM".into(),
            integrated_lufs: Some(-20.0),
            true_peak_dbtp: -6.0,
            true_peak_linear: 0.501,
            loudness_range_lu: 3.0,
            block_histogram_json: "[[500,50]]".into(),
            updated_at: 101,
        };
        resolver.save_loudness(p1).await.unwrap();
        resolver.save_loudness(p2).await.unwrap();

        let (t1_lufs, t1_tp) = resolver
            .load_loudness(
                "BV1HOSTALBUM:1".into(),
                "BV1HOSTALBUM".into(),
                LoudnessMode::Track,
            )
            .await
            .unwrap()
            .expect("track loudness hit");
        assert_eq!(t1_lufs, Some(-14.0));
        assert!((t1_tp - 0.841).abs() < 1e-3);

        let (alb1_lufs, alb1_tp) = resolver
            .load_loudness(
                "BV1HOSTALBUM:1".into(),
                "BV1HOSTALBUM".into(),
                LoudnessMode::Album,
            )
            .await
            .unwrap()
            .expect("album loudness hit for p1");
        let (alb2_lufs, alb2_tp) = resolver
            .load_loudness(
                "BV1HOSTALBUM:2".into(),
                "BV1HOSTALBUM".into(),
                LoudnessMode::Album,
            )
            .await
            .unwrap()
            .expect("album loudness hit for p2");

        // Both parts share identical BS.1770-4 gated album LUFS (~ -16.03 LUFS) while keeping per-track True Peak!
        assert_eq!(alb1_lufs, alb2_lufs);
        let alb = alb1_lufs.unwrap();
        assert!(alb > -16.5 && alb < -15.5, "unexpected album LUFS: {alb}");
        assert!((alb1_tp - 0.841).abs() < 1e-3);
        assert!((alb2_tp - 0.501).abs() < 1e-3);
    }

    #[tokio::test]
    async fn l02_search_cancel_registry_supersedes_and_isolates_scopes() {
        let reg = SearchCancelRegistry::default();

        let (id1, mut rx1) = reg.begin("main");
        let (id_pal, mut rx_pal) = reg.begin("palette");

        // Starting a newer search in "main" immediately cancels the prior "main" search
        // without affecting "palette".
        let (id2, mut rx2) = reg.begin("main");
        assert!(rx1.changed().await.is_ok());
        assert!(*rx1.borrow());
        assert!(!*rx_pal.borrow());
        assert!(!*rx2.borrow());

        // Finishing stale `id1` MUST NOT drop active `id2`.
        reg.finish("main", id1);
        reg.cancel("main");
        assert!(rx2.changed().await.is_ok());
        assert!(*rx2.borrow());

        // Explicit cancel("all") cancels remaining active scopes.
        assert!(!*rx_pal.borrow());
        reg.cancel("all");
        assert!(rx_pal.changed().await.is_ok());
        assert!(*rx_pal.borrow());

        reg.finish("palette", id_pal);
        reg.finish("main", id2);
    }
}
