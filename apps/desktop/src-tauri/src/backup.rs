use crate::{persist_playback_session, themes::scan_local_theme_files, AppState};
use sonora_shared::{SonoraError, ThemeManifest};
use sonora_store::db::backup::{Policy, Preview, Receipt, Section};
use tauri::{AppHandle, State, WebviewWindow};

fn main_only(window: &WebviewWindow) -> Result<(), SonoraError> {
    if window.label() != "main" {
        return Err(SonoraError::InvalidInput("仅主窗口可管理备份".into()));
    }
    Ok(())
}

fn local_themes(state: &AppState) -> Vec<ThemeManifest> {
    let mut files = scan_local_theme_files(state.themes.themes_dir());
    let builtins = sonora_shared::builtin_themes();
    files.retain(|file| !builtins.iter().any(|b| b.id == file.id));
    files
}

#[tauri::command]
pub async fn backup_export(
    window: WebviewWindow,
    state: State<'_, AppState>,
    sections: Vec<Section>,
) -> Result<String, SonoraError> {
    main_only(&window)?;
    let files = if sections.contains(&Section::Themes) {
        local_themes(&state)
    } else {
        vec![]
    };
    state
        .db
        .export_backup(&state.cache, &sections, &files)
        .await
}

#[tauri::command]
pub async fn backup_preview(
    window: WebviewWindow,
    state: State<'_, AppState>,
    text: String,
) -> Result<Preview, SonoraError> {
    main_only(&window)?;
    state.db.preview_backup(&text, &local_themes(&state)).await
}

#[tauri::command]
pub async fn backup_import(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    text: String,
    token: String,
    sections: Vec<Section>,
    policy: Policy,
) -> Result<Receipt, SonoraError> {
    main_only(&window)?;
    let receipt = state
        .db
        .import_backup(
            &state.cache,
            &text,
            &local_themes(&state),
            &sections,
            policy,
            &token,
        )
        .await?;
    if receipt.written > 0 {
        // Explicitly confirmed in the import dialog. Rehydrate all window and
        // device state, including the update scheduler, after the transaction.
        persist_playback_session(&state.db, &state.audio).await;
        app.request_restart();
    }
    Ok(receipt)
}
