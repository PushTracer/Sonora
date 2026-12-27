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

#[tauri::command]
pub async fn configure_floating(
    app: AppHandle,
    window: tauri::WebviewWindow,
    kind: String,
    open: bool,
    locked: bool,
) -> Result<(), SonoraError> {
    if !matches!(kind.as_str(), "mini" | "lyrics")
        || (window.label() != "main" && (window.label() != kind || open))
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
        pos.x >= p.x
            && pos.x < p.x + size.width as i32 - 40
            && pos.y >= p.y
            && pos.y < p.y + size.height as i32 - 40
    }) {
        win.center().map_err(err)?;
    }
    win.show().map_err(err)?;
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
