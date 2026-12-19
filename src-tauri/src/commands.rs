use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::config::{Settings, MAX_MEMORY_MB, MIN_MEMORY_MB};
use crate::error::{AppError, AppResult};
use crate::state::AppState;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    pub os: &'static str,
    pub arch: &'static str,
    pub data_dir: String,
    pub game_dir: String,
    pub portable: bool,
    pub min_memory_mb: u32,
    pub max_memory_mb: u32,
}

#[tauri::command]
pub fn app_info(app: AppHandle, state: State<'_, AppState>) -> AppInfo {
    AppInfo {
        version: app.package_info().version.to_string(),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        data_dir: state.paths.root.display().to_string(),
        game_dir: state.paths.minecraft_dir().display().to_string(),
        portable: state.paths.portable,
        min_memory_mb: MIN_MEMORY_MB,
        max_memory_mb: MAX_MEMORY_MB,
    }
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Settings {
    state.settings()
}

/// Saves the settings sent by the interface and returns them as stored (after range checks).
#[tauri::command]
pub fn save_settings(state: State<'_, AppState>, settings: Settings) -> AppResult<Settings> {
    let settings = settings.sanitized();
    settings.save(&state.paths.settings_file())?;
    *state.settings.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = settings.clone();
    Ok(settings)
}

/// Opens the game folder (mods, config, saves...) in Explorer / Finder.
#[tauri::command]
pub fn open_game_dir(app: AppHandle, state: State<'_, AppState>) -> AppResult<()> {
    let dir = state.paths.minecraft_dir();
    std::fs::create_dir_all(&dir)?;
    app.opener()
        .open_path(dir.display().to_string(), None::<&str>)
        .map_err(|error| AppError::msg(format!("No se pudo abrir la carpeta del juego: {error}")))
}
