use std::collections::HashMap;
use std::sync::{
    atomic::{AtomicU32, Ordering},
    Arc, Mutex,
};
use std::time::Duration;

use sonora_shared::{SonoraError, SyncEvent};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::State;
use tokio::sync::broadcast::error::RecvError;

use crate::AppState;

const MAX_CONSECUTIVE_SEND_ERRS: u32 = 10;

struct Stream {
    id: u32,
    task: tokio::task::JoinHandle<()>,
    pending: Arc<AtomicU32>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Default)]
pub struct Subscriptions(Mutex<HashMap<(String, &'static str), Stream>>);

impl Subscriptions {
    pub fn close_window(&self, label: &str) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(owner, _), _| owner != label);
    }
    fn register(
        &self,
        label: &str,
        kind: &'static str,
        stream: Stream,
        engine: &sonora_audio::AudioEngine,
    ) {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        map.insert((label.into(), kind), stream);
        if kind == "fft" {
            engine.set_spectrum_subscribed(true);
        }
    }

    fn remove(&self, label: &str, id: u32, engine: &sonora_audio::AudioEngine) {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|(owner, kind), stream| {
            if owner != label || stream.id != id {
                return true;
            }
            if *kind == "fft" {
                engine.set_spectrum_subscribed(false);
            }
            false
        });
    }
}

#[tauri::command]
pub fn unsubscribe_stream(
    window: tauri::WebviewWindow,
    streams: State<'_, Subscriptions>,
    state: State<'_, AppState>,
    id: u32,
) {
    streams.remove(window.label(), id, &state.audio);
}

// Bound binary frames in flight. The next tick reads the newest engine state;
// frames missed while a WebView is busy are never queued for replay.
#[tauri::command]
pub fn stream_ack(window: tauri::WebviewWindow, streams: State<'_, Subscriptions>, id: u32) {
    let map = streams.0.lock().unwrap_or_else(|e| e.into_inner());
    for ((label, _), stream) in map.iter() {
        if label == window.label() && stream.id == id {
            let _ = stream
                .pending
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
                    Some(v.saturating_sub(8))
                });
        }
    }
}

fn encode_tick(pos_ms: u64, buf_ms: u64, st: u8) -> Vec<u8> {
    let mut buf = Vec::with_capacity(17);
    buf.extend_from_slice(&pos_ms.to_le_bytes());
    buf.extend_from_slice(&buf_ms.to_le_bytes());
    buf.push(st);
    buf
}

fn encode_spectrum(bands: [f32; 32]) -> Vec<u8> {
    bands.into_iter().flat_map(f32::to_le_bytes).collect()
}

/// Emits 17-byte binary frames at 20Hz: `u64 position_ms | u64 buffered_ms | u8 state` (LE).
/// Reads directly from lock-free atomics in `AudioEngine`. Zero JSON overhead.
#[tauri::command]
pub async fn subscribe_playback_tick(
    window: tauri::WebviewWindow,
    streams: State<'_, Subscriptions>,
    state: State<'_, AppState>,
    channel: Channel<InvokeResponseBody>,
) -> Result<(), SonoraError> {
    let desktop_lyrics = window.label() == "lyrics";
    let engine = state.audio.clone();
    let id = channel.id();
    let pending = Arc::new(AtomicU32::new(0));
    let sent = pending.clone();
    let task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(50));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut consecutive_errs = 0u32;
        loop {
            interval.tick().await;
            if (!desktop_lyrics && !engine.is_ui_visible()) || sent.load(Ordering::Relaxed) >= 16 {
                continue;
            }
            let (pos_ms, buf_ms, st) = engine.live_tick();
            let buf = encode_tick(pos_ms, buf_ms, st);

            sent.fetch_add(1, Ordering::Relaxed);
            if channel.send(InvokeResponseBody::Raw(buf)).is_err() {
                sent.fetch_sub(1, Ordering::Relaxed);
                consecutive_errs += 1;
                if consecutive_errs >= MAX_CONSECUTIVE_SEND_ERRS {
                    break;
                }
            } else {
                consecutive_errs = 0;
            }
        }
    });
    streams.register(
        window.label(),
        "tick",
        Stream { id, pending, task },
        &state.audio,
    );
    Ok(())
}

/// Emits 128-byte binary frames (`32 * f32 LE`) at 60Hz ONLY while UI is visible & subscribed.
#[tauri::command]
pub async fn subscribe_spectrum(
    window: tauri::WebviewWindow,
    streams: State<'_, Subscriptions>,
    state: State<'_, AppState>,
    channel: Channel<InvokeResponseBody>,
) -> Result<(), SonoraError> {
    let engine = state.audio.clone();
    let id = channel.id();
    let pending = Arc::new(AtomicU32::new(0));
    let sent = pending.clone();
    let task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_micros(16_667));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut consecutive_errs = 0u32;
        loop {
            interval.tick().await;
            if !engine.is_spectrum_subscribed() || sent.load(Ordering::Relaxed) >= 16 {
                continue;
            }
            let bands = engine.latest_spectrum();
            let bytes = encode_spectrum(bands);
            sent.fetch_add(1, Ordering::Relaxed);
            if channel.send(InvokeResponseBody::Raw(bytes)).is_err() {
                sent.fetch_sub(1, Ordering::Relaxed);
                consecutive_errs += 1;
                if consecutive_errs >= MAX_CONSECUTIVE_SEND_ERRS {
                    break;
                }
            } else {
                consecutive_errs = 0;
            }
        }
    });
    streams.register(
        window.label(),
        "fft",
        Stream { id, pending, task },
        &state.audio,
    );
    Ok(())
}

#[tauri::command]
pub async fn subscribe_sync_events(
    streams: State<'_, Subscriptions>,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    channel: Channel<SyncEvent>,
) -> Result<(), SonoraError> {
    let tray = window.label() != "main";
    let mut rx = state.sync_tx.subscribe();
    let id = channel.id();
    let engine = state.audio.clone();
    let task = tokio::spawn(async move {
        let mut consecutive_errs = 0u32;
        loop {
            match rx.recv().await {
                Ok(evt) => {
                    if tray
                        && !matches!(
                            &evt,
                            SyncEvent::PlaybackChanged { .. }
                                | SyncEvent::DeviceStatusChanged { .. }
                                | SyncEvent::ThemeChanged { .. }
                                | SyncEvent::LyricsChanged { .. }
                                | SyncEvent::FloatingChanged { .. }
                                | SyncEvent::ToggleDesktopLyrics
                        )
                    {
                        continue;
                    }
                    // Discrete low-frequency sync events (PlaybackChanged, QueueChanged,
                    // DeviceStatusChanged, ThemeChanged, UpdateChanged, etc.) MUST always be
                    // delivered even when the main window is hidden so tray-menu and background
                    // listeners never drift out of sync (A05).
                    if channel.send(evt).is_err() {
                        consecutive_errs += 1;
                        if consecutive_errs >= MAX_CONSECUTIVE_SEND_ERRS {
                            break;
                        }
                    } else {
                        consecutive_errs = 0;
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    while rx.try_recv().is_ok() {}
                    let _ = channel.send(SyncEvent::PlaybackChanged {
                        snapshot: engine.snapshot().await,
                    });
                    let _ = channel.send(SyncEvent::DeviceStatusChanged {
                        status: engine.device_status().await,
                    });
                    if !tray {
                        let _ = channel.send(SyncEvent::QueueChanged {
                            queue: engine.queue_snapshot().await,
                        });
                    }
                }
                Err(RecvError::Closed) => break,
            }
        }
    });
    streams.register(
        window.label(),
        "sync",
        Stream {
            id,
            pending: Arc::default(),
            task,
        },
        &state.audio,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_wire_contract() {
        use sonora_shared::{AudioQualityPref::*, PlaybackState::*};
        let data: serde_json::Value =
            serde_json::from_str(include_str!("../../ui/src/test/contract.json")).unwrap();
        let states = [Idle, Buffering, Playing, Paused, Error];
        assert_eq!(serde_json::json!(states), data["states"]);
        assert_eq!(states.map(|s| s.to_u8()), [0, 1, 2, 3, 4]);
        assert_eq!(
            serde_json::json!([AutoMax, LosslessOnlyFallbackHQ, HighAac, DataSaver]),
            data["quality"]
        );
        assert_eq!(
            serde_json::json!(encode_tick(0x1_0000_0201, 0x0203_0405_0607, 2)),
            data["tick"]
        );
        assert_eq!(
            serde_json::json!(encode_spectrum(std::array::from_fn(|i| i as f32 / 32.0))),
            data["bands"]
        );
    }

    #[tokio::test]
    async fn f02_replacement_and_late_unsubscribe_are_scoped() {
        let streams = Subscriptions::default();
        let engine = sonora_audio::AudioEngine::idle_for_test();
        for id in [1, 2] {
            let task = tokio::spawn(std::future::pending());
            streams.register(
                "main",
                "fft",
                Stream {
                    id,
                    task,
                    pending: Arc::default(),
                },
                &engine,
            );
        }
        streams.remove("main", 1, &engine);
        streams.remove("tray-menu", 2, &engine);
        assert!(engine.is_spectrum_subscribed());
        engine.set_ui_visible(false);
        assert!(!engine.is_spectrum_subscribed());
        engine.set_ui_visible(true);
        assert!(engine.is_spectrum_subscribed());
        streams.remove("main", 2, &engine);
        assert!(!engine.is_spectrum_subscribed());
        assert!(engine.is_ui_visible());
        assert!(streams.0.lock().unwrap().is_empty());
    }
}
