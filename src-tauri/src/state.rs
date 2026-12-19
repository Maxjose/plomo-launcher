use std::sync::Mutex;

use crate::accounts::AccountManager;
use crate::config::Settings;
use crate::minecraft::LaunchController;
use crate::paths::DataPaths;
use crate::updater::PackManager;

/// Shared state handed to every command through `tauri::State`.
pub struct AppState {
    pub paths: DataPaths,
    pub settings: Mutex<Settings>,
    pub pack: PackManager,
    pub launcher: LaunchController,
    pub accounts: AccountManager,
}

impl AppState {
    pub fn new(paths: DataPaths, settings: Settings) -> Self {
        let alpha = settings.alpha_channel;
        let accounts = AccountManager::load(&paths.root);
        Self {
            paths,
            settings: Mutex::new(settings),
            pack: PackManager::new(alpha),
            launcher: LaunchController::new(),
            accounts,
        }
    }

    pub fn settings(&self) -> Settings {
        self.settings
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn set_active_account(&self, account_id: Option<String>) {
        let mut guard = self
            .settings
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.active_account = account_id;
        let _ = guard.save(&self.paths.settings_file());
    }
}
