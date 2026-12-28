use super::*;

#[tauri::command]
pub async fn configure_hotkeys(app: AppHandle, keys: [String; 4]) -> Result<(), SonoraError> {
    let handle = app.clone();
    let (send, recv) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let state = handle.state::<AppState>();
        let result = state
            ._hotkeys
            .lock()
            .ok()
            .and_then(|mut guard| guard.as_mut().map(|m| m.configure(&keys)))
            .unwrap_or_else(|| Err("快捷键服务不可用".into()));
        let _ = send.send(result);
    })
    .map_err(|e| SonoraError::Internal(e.to_string()))?;
    recv.await
        .map_err(|_| SonoraError::Cancelled)?
        .map_err(SonoraError::InvalidInput)
}

fn visible(x: i32, y: i32, left: i32, top: i32, width: u32, height: u32) -> bool {
    let dx = i64::from(x) - i64::from(left);
    let dy = i64::from(y) - i64::from(top);
    dx >= 0 && dy >= 0 && dx < i64::from(width) - 40 && dy < i64::from(height) - 40
}
#[cfg(test)]
#[test]
fn d03_negative_origin_and_disconnected_monitor() {
    assert!(visible(-1800, 125, -1920, -100, 1920, 1080));
    assert!(!visible(-1800, 125, 0, 0, 3840, 2160));
    assert!(!visible(3830, 0, 0, 0, 3840, 2160));
    assert!(visible(4000, -900, 3840, -1024, 1600, 1024));
}

pub(crate) fn announce(app: &AppHandle, kind: &str, open: bool) {
    #[cfg(target_os = "linux")]
    if kind == "lyrics" {
        if let Some(item) = app.try_state::<tauri::menu::MenuItem<tauri::Wry>>() {
            let _ = item.set_text(if open {
                "隐藏桌面歌词"
            } else {
                "显示桌面歌词"
            });
        }
    }
    let _ = app
        .state::<AppState>()
        .sync_tx
        .send(SyncEvent::FloatingChanged {
            kind_name: kind.into(),
            open,
        });
}

#[tauri::command]
pub async fn desktop_lyrics_visible(app: AppHandle) -> bool {
    app.get_webview_window("lyrics")
        .is_some_and(|w| w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(false))
}

#[tauri::command]
pub async fn configure_floating(
    app: AppHandle,
    window: tauri::WebviewWindow,
    kind: String,
    open: bool,
    locked: bool,
) -> Result<(), SonoraError> {
    if !matches!(kind.as_str(), "mini" | "lyrics")
        || !(window.label() == "main"
            || (window.label() == "tray-menu" && kind == "lyrics")
            || (window.label() == kind && !open))
    {
        return Err(SonoraError::InvalidInput("无权操作此窗口".into()));
    }
    let err = |e: tauri::Error| SonoraError::Internal(e.to_string());
    if !open {
        if let Some(win) = app.get_webview_window(&kind) {
            win.destroy().map_err(err)?;
        }
        return Ok(());
    }
    let lyrics = kind == "lyrics";
    let win = if let Some(w) = app.get_webview_window(&kind) {
        w
    } else {
        WebviewWindowBuilder::new(
            &app,
            &kind,
            WebviewUrl::App(format!("index.html#{kind}").into()),
        )
        .title(if lyrics {
            "Sonora 桌面歌词"
        } else {
            "Sonora 迷你播放器"
        })
        .inner_size(
            if lyrics { 680.0 } else { 380.0 },
            if lyrics { 108.0 } else { 84.0 },
        )
        .min_inner_size(300.0, 72.0)
        .decorations(false)
        .transparent(true)
        .background_color(Color(0, 0, 0, 0))
        .shadow(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .center()
        .visible(false)
        .build()
        .map_err(err)?
    };
    win.set_ignore_cursor_events(lyrics && locked)
        .map_err(err)?;
    // Move back into view if the last monitor has been disconnected.
    let pos = win.outer_position().map_err(err)?;
    let monitors = win.available_monitors().map_err(err)?;
    if !monitors.iter().any(|m| {
        let p = m.position();
        let size = m.size();
        visible(pos.x, pos.y, p.x, p.y, size.width, size.height)
    }) {
        win.center().map_err(err)?;
    }
    win.show().map_err(err)?;
    if win.is_minimized().map_err(err)? {
        win.unminimize().map_err(err)?;
    }
    announce(&app, &kind, true);
    Ok(())
}

#[tauri::command]
pub async fn current_desktop_lyrics(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Option<LyricsEntry>, SonoraError> {
    let Some(t) = state.audio.snapshot().await.current_track else {
        return Ok(None);
    };
    let key = format!("{}:{}", t.bvid, t.cid);
    if let Some(entry) = state.db.get_lyrics(&key).await? {
        return Ok(Some(entry));
    }
    lyrics_get(
        window,
        state,
        t.bvid,
        t.cid,
        t.title,
        t.owner_name,
        Some(false),
    )
    .await
    .map(Some)
}
