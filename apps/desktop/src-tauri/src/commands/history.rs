use super::*;

#[tauri::command]
pub async fn play_history_list(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    limit: Option<i64>,
) -> Result<Vec<PlayHistoryEntry>, SonoraError> {
    require_main(&window)?;
    state
        .db
        .list_play_history(limit.unwrap_or(50).clamp(1, 500))
        .await
}

#[tauri::command]
pub async fn history_page(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    search: String,
    page: i64,
    through_id: Option<i64>,
) -> Result<sonora_store::db::history::HistoryPage, SonoraError> {
    require_main(&window)?;
    state.db.history_page(&search, page, through_id).await
}

#[tauri::command]
pub async fn history_delete(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    ids: Vec<i64>,
    all: bool,
    through_id: i64,
) -> Result<u64, SonoraError> {
    require_main(&window)?;
    state.db.delete_history(&ids, all, through_id).await
}
