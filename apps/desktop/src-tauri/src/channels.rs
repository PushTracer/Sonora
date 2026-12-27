use std::time::Duration;

use sonora_shared::{SonoraError, SyncEvent};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::State;
use tokio::sync::broadcast::error::RecvError;

use crate::AppState;

const MAX_CONSECUTIVE_SEND_ERRS: u32 = 10;

/// Emits 17-byte binary frames at 20Hz: `u64 position_ms | u64 buffered_ms | u8 state` (LE).
/// Reads directly from lock-free atomics in `AudioEngine`. Zero JSON overhead.
#[tauri::command]
pub async fn subscribe_playback_tick(
    state: State<'_, AppState>,
    channel: Channel<InvokeResponseBody>,
) -> Result<(), SonoraError> {
    let engine = state.audio.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(50));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut consecutive_errs = 0u32;
        loop {
            interval.tick().await;
            if !engine.is_spectrum_subscribed() {
                continue;
            }
            let (pos_ms, buf_ms, st) = engine.live_tick();
            let mut buf = Vec::with_capacity(17);
            buf.extend_from_slice(&pos_ms.to_le_bytes());
            buf.extend_from_slice(&buf_ms.to_le_bytes());
            buf.push(st);

            if channel.send(InvokeResponseBody::Raw(buf)).is_err() {
                consecutive_errs += 1;
                if consecutive_errs >= MAX_CONSECUTIVE_SEND_ERRS {
                    break;
                }
            } else {
                consecutive_errs = 0;
            }
        }
    });
    Ok(())
}

/// Emits 128-byte binary frames (`32 * f32 LE`) at 60Hz ONLY while UI is visible & subscribed.
#[tauri::command]
pub async fn subscribe_spectrum(
    state: State<'_, AppState>,
    channel: Channel<InvokeResponseBody>,
) -> Result<(), SonoraError> {
    let engine = state.audio.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_micros(16_667));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut consecutive_errs = 0u32;
        loop {
            interval.tick().await;
            if !engine.is_spectrum_subscribed() {
                continue;
            }
            let bands = engine.latest_spectrum();
            let mut bytes = Vec::with_capacity(32 * 4);
            for b in bands {
                bytes.extend_from_slice(&b.to_le_bytes());
            }
            if channel.send(InvokeResponseBody::Raw(bytes)).is_err() {
                consecutive_errs += 1;
                if consecutive_errs >= MAX_CONSECUTIVE_SEND_ERRS {
                    break;
                }
            } else {
                consecutive_errs = 0;
            }
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn subscribe_sync_events(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    channel: Channel<SyncEvent>,
) -> Result<(), SonoraError> {
    let tray = window.label() == "tray-menu";
    let mut rx = state.sync_tx.subscribe();
    tokio::spawn(async move {
        let mut consecutive_errs = 0u32;
        loop {
            match rx.recv().await {
                Ok(evt) => {
                    if tray && !matches!(&evt, SyncEvent::PlaybackChanged { .. }
                        | SyncEvent::DeviceStatusChanged { .. } | SyncEvent::ThemeChanged { .. }) {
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
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            }
        }
    });
    Ok(())
}
