use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_opener::OpenerExt;

use crate::accounts::AccountsSnapshot;
use crate::config::{Settings, MAX_MEMORY_MB, MIN_MEMORY_MB};
use crate::error::{AppError, AppResult};
use crate::state::AppState;
use crate::updater::{PackSnapshot, VerifyOutcome};

pub const EVENT_PACK_PROGRESS: &str = "pack://progress";
pub const EVENT_VERIFY_PROGRESS: &str = "pack://verify-progress";
pub const EVENT_LAUNCH_PROGRESS: &str = "launch://progress";
pub const EVENT_LAUNCH_STATE: &str = "launch://state";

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
    *state
        .settings
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = settings.clone();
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

#[tauri::command]
pub async fn pack_status(state: State<'_, AppState>) -> AppResult<PackSnapshot> {
    Ok(state.pack.snapshot(&state.paths).await)
}

#[tauri::command]
pub async fn pack_check(state: State<'_, AppState>) -> AppResult<PackSnapshot> {
    let alpha = state.settings().alpha_channel;
    Ok(state.pack.check(&state.paths, alpha).await)
}

#[tauri::command]
pub async fn pack_install(app: AppHandle, state: State<'_, AppState>) -> AppResult<PackSnapshot> {
    let pack_handle = app.clone();
    let snapshot = state
        .pack
        .install(&state.paths, move |progress| {
            let _ = pack_handle.emit(EVENT_PACK_PROGRESS, &progress);
        })
        .await?;

    // Also prepare Java, libraries and Minecraft assets right after installing/updating the pack
    // so that when the button switches to PLAY, launching the game is immediate.
    let prep_handle = app.clone();
    crate::minecraft::LaunchController::prepare_runtime(&state.paths, move |progress| {
        let _ = prep_handle.emit(EVENT_LAUNCH_PROGRESS, &progress);
    })
    .await?;

    Ok(snapshot)
}

#[tauri::command]
pub async fn pack_verify(app: AppHandle, state: State<'_, AppState>) -> AppResult<VerifyOutcome> {
    let alpha = state.settings().alpha_channel;
    let handle = app.clone();
    state
        .pack
        .verify(&state.paths, alpha, move |progress| {
            let _ = handle.emit(EVENT_VERIFY_PROGRESS, &progress);
        })
        .await
}

#[tauri::command]
pub async fn pack_cancel(state: State<'_, AppState>) -> AppResult<()> {
    state.pack.cancel().await;
    Ok(())
}

#[tauri::command]
pub async fn accounts_list(state: State<'_, AppState>) -> AppResult<AccountsSnapshot> {
    let active = state.settings().active_account;
    Ok(state.accounts.snapshot(active).await)
}

#[tauri::command]
pub async fn account_add_offline(
    state: State<'_, AppState>,
    username: String,
) -> AppResult<AccountsSnapshot> {
    let record = state.accounts.add_offline(&username).await?;
    state.set_active_account(Some(record.id.clone()));
    Ok(state.accounts.snapshot(Some(record.id)).await)
}

#[tauri::command]
pub async fn account_login_microsoft(
    app: AppHandle,
    state: State<'_, AppState>,
) -> AppResult<AccountsSnapshot> {
    let opener = app.clone();
    let record = state
        .accounts
        .login_microsoft(move |url| {
            opener
                .opener()
                .open_url(url, None::<&str>)
                .map_err(|e| AppError::msg(format!("No se pudo abrir el navegador: {e}")))
        })
        .await?;
    state.set_active_account(Some(record.id.clone()));
    Ok(state.accounts.snapshot(Some(record.id)).await)
}

#[tauri::command]
pub async fn account_cancel_login(state: State<'_, AppState>) -> AppResult<()> {
    state.accounts.cancel_microsoft_login().await;
    Ok(())
}

#[tauri::command]
pub async fn account_select(
    state: State<'_, AppState>,
    account_id: String,
) -> AppResult<AccountsSnapshot> {
    state.set_active_account(Some(account_id.clone()));
    Ok(state.accounts.snapshot(Some(account_id)).await)
}

#[tauri::command]
pub async fn account_remove(
    state: State<'_, AppState>,
    account_id: String,
) -> AppResult<AccountsSnapshot> {
    let next_active = state.accounts.remove(&account_id).await?;
    let current = state.settings().active_account;
    let resolved = if current.as_deref() == Some(account_id.as_str()) {
        state.set_active_account(next_active.clone());
        next_active
    } else {
        current
    };
    Ok(state.accounts.snapshot(resolved).await)
}

#[tauri::command]
pub async fn launch_game(app: AppHandle, state: State<'_, AppState>) -> AppResult<String> {
    let settings = state.settings();
    let account = state
        .accounts
        .resolve_for_launch(settings.active_account.clone())
        .await?;

    let progress_handle = app.clone();
    let state_handle = app.clone();
    state
        .launcher
        .prepare_and_launch(
            state.paths.clone(),
            settings.memory_mb,
            account,
            move |progress| {
                let _ = progress_handle.emit(EVENT_LAUNCH_PROGRESS, &progress);
            },
            move |ev| {
                let _ = state_handle.emit(EVENT_LAUNCH_STATE, &ev);
            },
        )
        .await
}
