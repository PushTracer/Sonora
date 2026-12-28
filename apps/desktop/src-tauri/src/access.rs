use tauri::{ipc::Invoke, Runtime};

const TRAY: &[&str] = &[
    "desktop_lyrics_visible",
    "configure_floating",
    "player_get_snapshot",
    "player_get_device_status",
    "player_next",
    "player_prev",
    "player_toggle_pause",
    "player_retry",
    "theme_get_active",
    "subscribe_sync_events",
    "unsubscribe_stream",
    "window_show_main",
    "window_hide_tray_menu",
    "perf_monitor_enabled",
    "perf_monitor_set_open",
    "app_quit",
];

const MONITOR: &[&str] = &[
    "perf_get_metrics",
    "perf_monitor_set_open",
    "theme_get_active",
];

fn allowed(label: &str, command: &str) -> bool {
    match label {
        "main" => true,
        "mini" | "lyrics" => {
            matches!(
                command,
                "player_get_snapshot"
                    | "subscribe_sync_events"
                    | "unsubscribe_stream"
                    | "configure_floating"
            ) || (label == "lyrics"
                && matches!(
                    command,
                    "current_desktop_lyrics" | "subscribe_playback_tick" | "stream_ack"
                ))
                || (label == "mini"
                    && matches!(
                        command,
                        "player_next" | "player_prev" | "player_toggle_pause" | "window_show_main"
                    ))
        }
        "tray-menu" => TRAY.contains(&command),
        "perf-monitor" => MONITOR.contains(&command),
        _ => false,
    }
}

// Derive the caller from Tauri's webview handle. URL hashes and payload fields
// merely select UI state and never grant permissions.
pub fn guard<R: Runtime>(dispatch: impl Fn(Invoke<R>) -> bool) -> impl Fn(Invoke<R>) -> bool {
    move |invoke| {
        if allowed(
            invoke.message.webview_ref().label(),
            invoke.message.command(),
        ) {
            dispatch(invoke)
        } else {
            invoke.resolver.reject("当前窗口无权执行此操作");
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn l10_real_invoke_uses_window_label_even_with_forged_payload() {
        use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};

        // Exercise Tauri's IPC transport but never execute destructive handlers.
        let app = mock_builder()
            .invoke_handler(guard(|invoke| {
                invoke.resolver.resolve(true);
                true
            }))
            .build(mock_context(noop_assets()))
            .unwrap();
        for (label, cases) in [
            (
                "main",
                [("history_delete", true), ("settings_get_all", true)],
            ),
            ("tray-menu", [("player_next", true), ("auth_logout", false)]),
            (
                "perf-monitor",
                [("perf_get_metrics", true), ("player_next", false)],
            ),
            (
                "unknown",
                [("theme_get_active", false), ("backup_export", false)],
            ),
        ] {
            let view = tauri::WebviewWindowBuilder::new(&app, label, Default::default())
                .build()
                .unwrap();
            for (cmd, expected) in cases {
                let result = get_ipc_response(
                    &view,
                    tauri::webview::InvokeRequest {
                        cmd: cmd.into(),
                        callback: tauri::ipc::CallbackFn(0),
                        error: tauri::ipc::CallbackFn(1),
                        url: "http://tauri.localhost/#main".parse().unwrap(),
                        body: tauri::ipc::InvokeBody::Json(serde_json::json!({"label":"main"})),
                        headers: Default::default(),
                        invoke_key: INVOKE_KEY.into(),
                    },
                );
                assert_eq!(result.is_ok(), expected, "{label} {cmd}");
                if let Err(e) = result {
                    assert_eq!(e, "当前窗口无权执行此操作");
                }
            }
        }
    }

    #[test]
    fn l10_command_matrix() {
        for cmd in [
            "backup_export",
            "history_delete",
            "cache_clear",
            "auth_logout",
            "settings_get_all",
            "settings_update",
            "theme_install_from_url",
        ] {
            assert!(allowed("main", cmd));
            for label in ["tray-menu", "perf-monitor", "mini", "lyrics", "unknown"] {
                assert!(!allowed(label, cmd));
            }
        }
        assert!(allowed("tray-menu", "player_next"));
        for cmd in ["desktop_lyrics_visible", "configure_floating"] {
            assert!(allowed("tray-menu", cmd));
            assert!(!allowed("perf-monitor", cmd));
            assert!(!allowed("unknown", cmd));
        }
        assert!(!allowed("perf-monitor", "player_next"));
        assert!(allowed("perf-monitor", "perf_get_metrics"));
        assert!(!allowed("tray-menu", "perf_get_metrics"));
        assert!(!allowed("perf-monitor", "subscribe_sync_events"));
        assert!(!allowed("unknown", "theme_get_active"));
        let handlers = include_str!("lib.rs");
        for name in TRAY.iter().chain(MONITOR) {
            assert!(handlers.contains(&format!("::{name},")), "missing {name}");
        }
    }
}
