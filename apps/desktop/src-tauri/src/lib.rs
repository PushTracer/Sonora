mod channels;
mod commands;
mod metrics;
mod protocol;
mod themes;

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use metrics::PerfCollector;
use sonora_audio::{AudioCommand, AudioEngine, EngineEvent, StreamResolver};
use sonora_bili::{BiliClient, BiliCredentials};
use sonora_os::{apply_window_vibrancy, HotkeyAction, HotkeyManager, MediaControlAction, MediaControlsBridge};
use sonora_shared::{
    AudioQualityPref, ResolvedAudioStream, SonoraError, SyncEvent, TrackClipSegment,
};
use sonora_store::{ArtworkService, CacheManager, CoverSize, CredentialStore, Database, OsKeychainStore};
use themes::ThemeManager;
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::window::Color;
use tauri::{LogicalPosition, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tokio::sync::broadcast;
use tracing::{info, warn};

pub struct AppState {
    pub db: Database,
    pub bili: BiliClient,
    pub audio: AudioEngine,
    pub cache: CacheManager,
    pub artwork: ArtworkService,
    pub keychain: Arc<dyn CredentialStore>,
    pub sync_tx: broadcast::Sender<SyncEvent>,
    pub perf: Arc<PerfCollector>,
    pub themes: ThemeManager,
    _hotkeys: Mutex<Option<HotkeyManager>>,
}

struct BiliStreamResolver {
    client: BiliClient,
    db: Database,
}

impl StreamResolver for BiliStreamResolver {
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
            client.get_playurl(&bvid, resolved_cid, pref).await
        })
    }

    fn load_clip(
        &self,
        bvid: String,
        cid: i64,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Vec<TrackClipSegment>>, SonoraError>> + Send>> {
        let db = self.db.clone();
        Box::pin(async move {
            let clip = db.get_track_clip(&bvid, cid).await?;
            Ok(Some(clip.map(|c| c.segments).unwrap_or_default()))
        })
    }
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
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
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,sonora_bili=info,sonora_store=info,sonora_audio=info".into()),
        )
        .init();

    tauri::Builder::default()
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
            let bili = BiliClient::new()
                .map_err(|e| format!("failed to init Bilibili client: {e}"))?;
            let initial_settings = tauri::async_runtime::block_on(db.get_settings())
                .unwrap_or_default();

            let resolver: Arc<dyn StreamResolver> = Arc::new(BiliStreamResolver {
                client: bili.clone(),
                db: db.clone(),
            });
            let runtime_handle = tauri::async_runtime::handle().inner().clone();
            let audio = AudioEngine::new(
                cache.audio_dir().to_path_buf(),
                resolver,
                initial_settings.clone(),
                runtime_handle,
            );
            let perf = Arc::new(PerfCollector::new());
            let keychain: Arc<dyn CredentialStore> = Arc::new(OsKeychainStore::default());
            let (sync_tx, _) = broadcast::channel(128);

            // Restore credentials from OS Keychain into memory (never exposed to JS).
            if let Ok(Some(saved)) = keychain.load() {
                let creds = BiliCredentials {
                    sessdata: saved.sessdata,
                    bili_jct: saved.bili_jct,
                    dede_user_id: saved.dede_user_id,
                    dede_user_id_ck_md5: saved.dede_user_id_ck_md5,
                    refresh_token: saved.refresh_token,
                };
                tauri::async_runtime::block_on(bili.set_credentials(Some(creds)));
                info!("restored Bilibili credentials from OS keychain");
            }

            // Apply native Mica / Acrylic / NSVisualEffectView material & attach SMTC.
            let media_controls = if let Some(window) = app.get_webview_window("main") {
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
            } else {
                Arc::new(Mutex::new(MediaControlsBridge::disabled()))
            };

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
                            audio_for_hk.set_spectrum_subscribed(false);
                            let perf = app_handle_hk.state::<AppState>().perf.clone();
                            schedule_idle_trim(perf);
                        } else {
                            let _ = win.show();
                            let _ = win.set_focus();
                            audio_for_hk.set_spectrum_subscribed(true);
                        }
                    }
                }
            });

            // Forward AudioEngine events to UI SyncEvent channel, SQLite play_history, and OS SMTC.
            let mut engine_rx = audio.subscribe_events();
            let sync_tx_ev = sync_tx.clone();
            let db_ev = db.clone();
            let cache_ev = cache.clone();
            let artwork_ev = artwork.clone();
            let mc_ev = media_controls.clone();
            let audio_ev = audio.clone();
            let perf_ev = perf.clone();

            tauri::async_runtime::spawn(async move {
                loop {
                    match engine_rx.recv().await {
                        Ok(EngineEvent::SnapshotChanged(snap)) => {
                            if let Ok(mut mc) = mc_ev.lock() {
                                mc.sync_snapshot(&snap);
                            }
                            let _ = sync_tx_ev.send(SyncEvent::PlaybackChanged { snapshot: snap });
                        }
                        Ok(EngineEvent::QueueChanged(queue)) => {
                            let _ = sync_tx_ev.send(SyncEvent::QueueChanged { queue });
                        }
                        Ok(EngineEvent::TrackStarted(track)) => {
                            // Offload DB history write + 800px artwork fetch + SMTC metadata so
                            // SnapshotChanged(Playing) is never blocked.
                            let db_bg = db_ev.clone();
                            let cache_bg = cache_ev.clone();
                            let artwork_bg = artwork_ev.clone();
                            let mc_bg = mc_ev.clone();
                            let audio_bg = audio_ev.clone();
                            let perf_bg = perf_ev.clone();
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
                                let mut cover_uri: Option<String> = None;
                                if !track.cover_url.is_empty() {
                                    if let Ok((hash, _, palette)) = artwork_bg
                                        .fetch_or_get_cover(&track.cover_url, CoverSize::Large800)
                                        .await
                                    {
                                        if let Some(p) = palette {
                                            let _ = db_bg.update_track_palette(&track.bvid, &hash, &p).await;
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
                                if let Ok(mut mc) = mc_bg.lock() {
                                    mc.update_metadata(
                                        &track.title,
                                        &track.owner_name,
                                        cover_uri.as_deref(),
                                        (track.duration_sec.max(0) as u64) * 1000,
                                    );
                                }
                                if !audio_bg.is_spectrum_subscribed() {
                                    tokio::time::sleep(Duration::from_millis(600)).await;
                                    if !audio_bg.is_spectrum_subscribed() {
                                        let _ = tokio::task::spawn_blocking(move || {
                                            perf_bg.trim_idle_webview_memory()
                                        })
                                        .await;
                                    }
                                }
                            });
                        }
                        Ok(EngineEvent::QualityFallback { track_key, codec_label }) => {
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
            .inner_size(276.0, 260.0)
            .decorations(false)
            .transparent(true)
            .background_color(Color(18, 20, 30, 0))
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
                .background_color(Color(16, 18, 28, 0))
                .shadow(false)
                .always_on_top(true)
                .resizable(true)
                .center()
                .build()?;
            }

            let mut tray_builder = TrayIconBuilder::new()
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
                                    handle.state::<AppState>().audio.set_spectrum_subscribed(true);
                                }
                            }
                            MouseButton::Right => {
                                if let Some(tw) = handle.get_webview_window("tray-menu") {
                                    let popup_w = 276.0_f64;
                                    let popup_h = 260.0_f64;
                                    let scale = tw.scale_factor().unwrap_or(1.0);
                                    let click_x = position.x / scale;
                                    let click_y = position.y / scale;
                                    let mut target_x = click_x - popup_w * 0.5;
                                    let mut target_y = click_y - popup_h - 10.0;

                                    if let Ok(Some(mon)) = tw.primary_monitor() {
                                        let m_pos = mon.position().to_logical::<f64>(scale);
                                        let m_size = mon.size().to_logical::<f64>(scale);
                                        target_x = target_x
                                            .clamp(m_pos.x + 8.0, m_pos.x + m_size.width - popup_w - 8.0);
                                        target_y = target_y
                                            .clamp(m_pos.y + 8.0, m_pos.y + m_size.height - popup_h - 8.0);
                                    }

                                    let _ = tw.set_position(LogicalPosition::new(target_x, target_y));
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
            let _ = tray_builder.build(app)?;

            let state = AppState {
                db: db.clone(),
                bili: bili.clone(),
                audio,
                cache: cache.clone(),
                artwork,
                keychain,
                sync_tx: sync_tx.clone(),
                perf,
                themes,
                _hotkeys: Mutex::new(Some(hotkeys)),
            };
            app.manage(state);

            // Non-blocking background buvid init + session / cookie refresh verification + LRU cover trim.
            tauri::async_runtime::spawn(async move {
                let _ = cache.evict_covers_lru(initial_settings.cover_cache_limit_bytes);
                let _ = db.evict_audio_cache_lru(initial_settings.audio_cache_limit_bytes).await;
                if let Err(e) = bili.init_buvid().await {
                    warn!("buvid init skipped: {e}");
                }
                match bili.fetch_nav().await {
                    Ok((Some(account), _)) => {
                        let _ = db.upsert_account(&account).await;
                        let _ = sync_tx.send(SyncEvent::AccountUpdated {
                            is_logged_in: true,
                            is_vip: account.vip.is_vip(),
                        });
                        if let Ok(status) = bili.check_cookie_refresh().await {
                            if status.needs_refresh {
                                let _ = sync_tx.send(SyncEvent::CookieRefreshNeeded);
                            }
                        }
                    }
                    Ok((None, _)) => {}
                    Err(e) => warn!("background nav verification failed: {e}"),
                }
            });

            Ok(())
        })
        .on_window_event({
            let main_minimized = Arc::new(AtomicBool::new(false));
            move |window, event| match event {
                WindowEvent::Focused(false) if window.label() == "tray-menu" => {
                    let _ = window.hide();
                }
                WindowEvent::Resized(size) if window.label() == "main" => {
                    let is_min = window.is_minimized().unwrap_or(false)
                        || (size.width == 0 && size.height == 0);
                    let was_min = main_minimized.swap(is_min, Ordering::AcqRel);
                    let state = window.state::<AppState>();
                    if is_min && !was_min {
                        state.audio.set_spectrum_subscribed(false);
                        schedule_idle_trim(state.perf.clone());
                    } else if !is_min && was_min {
                        state.audio.set_spectrum_subscribed(true);
                    }
                }
                WindowEvent::CloseRequested { api, .. } if window.label() == "main" => {
                    let state = window.state::<AppState>();
                    let close_to_tray = tauri::async_runtime::block_on(state.db.get_settings())
                        .map(|s| s.close_to_tray)
                        .unwrap_or(true);
                    if close_to_tray {
                        api.prevent_close();
                        state.audio.set_spectrum_subscribed(false);
                        let _ = window.hide();
                        schedule_idle_trim(state.perf.clone());
                    }
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::ping,
            commands::auth_qr_generate,
            commands::auth_qr_poll,
            commands::auth_get_account,
            commands::auth_logout,
            commands::fav_list_folders,
            commands::fav_fetch_remote_folders,
            commands::fav_preview_remote_folder,
            commands::fav_preview_remote_folder_page,
            commands::fav_sync_now,
            commands::fav_get_folder_tracks,
            commands::fav_create_folder,
            commands::fav_edit_folder,
            commands::fav_delete_folder,
            commands::fav_deal_track,
            commands::playlist_list,
            commands::playlist_create,
            commands::playlist_get_items,
            commands::playlist_add_items,
            commands::playlist_import_items,
            commands::playlist_remove_item,
            commands::playlist_rename,
            commands::playlist_reorder,
            commands::playlist_delete,
            commands::player_play_track,
            commands::player_play_queue,
            commands::player_jump_queue,
            commands::player_toggle_pause,
            commands::player_resume,
            commands::player_next,
            commands::player_prev,
            commands::player_seek,
            commands::player_set_volume,
            commands::player_set_mute,
            commands::player_set_mode,
            commands::player_set_quality_pref,
            commands::player_set_eq,
            commands::player_set_loudness_norm,
            commands::player_set_crossfade,
            commands::player_set_clip_bypass,
            commands::track_clip_get,
            commands::track_clip_save,
            commands::track_clip_delete,
            commands::track_clip_list_bvids,
            commands::player_get_snapshot,
            commands::player_get_queue,
            commands::player_probe_quality,
            commands::play_history_list,
            commands::search_bili,
            commands::resolve_bili_input,
            commands::video_get_parts,
            commands::lyrics_get,
            commands::lyrics_search_candidates,
            commands::lyrics_select_candidate,
            commands::lyrics_set_offset,
            commands::lyrics_import_lrc,
            commands::settings_get_all,
            commands::settings_update,
            commands::cache_get_stats,
            commands::cache_clear,
            commands::ui_set_visibility,
            commands::window_show_main,
            commands::window_hide_tray_menu,
            commands::app_quit,
            commands::perf_get_metrics,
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
            channels::subscribe_playback_tick,
            channels::subscribe_spectrum,
            channels::subscribe_sync_events,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Sonora desktop application");
}

#[cfg(test)]
mod tests {
    use super::*;
    use sonora_audio::{ChunkedHttpSource, ChunkedHttpSourceConfig, DecodeStatus, DecoderBackend, SymphoniaDecoder};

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
                            ChunkedHttpSourceConfig {
                                cache_key: "live_test".into(),
                                cache_dir: cache_dir.clone(),
                                urls,
                                refresh_urls: None,
                                http_client: None,
                            },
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
                        let buffered_after_open = buffered.load(std::sync::atomic::Ordering::Relaxed);
                        println!(
                            "Instant open check: buffered_after_open={} bytes / total_len={} bytes",
                            buffered_after_open, total_len
                        );
                        let sr = decoder.sample_rate();
                        let ch = decoder.channels();
                        let bd = decoder.bit_depth();
                        let mut buf = Vec::new();
                        decoder.seek_ms(51_000).expect("immediate seek to 51s after open failed");
                        let mut seek_init_frames = 0usize;
                        if let DecodeStatus::Frames(n) =
                            decoder.decode_stereo_f32(&mut buf).expect("decode after immediate 51s seek failed")
                        {
                            seek_init_frames = n;
                        }
                        assert!(seek_init_frames > 0);
                        println!("Immediate 51s seek OK: frames={seek_init_frames}");
                        decoder.seek_ms(0).expect("seek back to 0ms after 51s failed");
                        let mut total_frames = 0usize;
                        for _ in 0..8 {
                            match decoder.decode_stereo_f32(&mut buf).expect("decode failed") {
                                DecodeStatus::Frames(n) => total_frames += n,
                                DecodeStatus::Eof => break,
                            }
                        }
                        decoder.seek_ms(10_000).expect("seek forward to 10s failed");
                        let mut seek_fwd_frames = 0usize;
                        if let DecodeStatus::Frames(n) =
                            decoder.decode_stereo_f32(&mut buf).expect("decode after 10s seek failed")
                        {
                            seek_fwd_frames = n;
                        }
                        decoder.seek_ms(0).expect("seek back to 0ms failed");
                        let mut seek_zero_frames = 0usize;
                        if let DecodeStatus::Frames(n) =
                            decoder.decode_stereo_f32(&mut buf).expect("decode after 0ms seek failed")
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

                (stream, total_len, sample_rate, channels, bit_depth, decoded_frames)
            });

        assert!(total_len > 0);
        assert!(decoded_frames > 0);
        assert!(stream.duration_ms > 0, "expected playurl timelength duration_ms > 0");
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
}
