use std::sync::Mutex;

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
}

impl AppState {
    pub fn new(paths: DataPaths, settings: Settings) -> Self {
        let alpha = settings.alpha_channel;
        Self {
            paths,
            settings: Mutex::new(settings),
            pack: PackManager::new(alpha),
            launcher: LaunchController::new(),
        }
    }

    pub fn settings(&self) -> Settings {
        self.settings
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}
