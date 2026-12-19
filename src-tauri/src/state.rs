use std::sync::Mutex;

use crate::config::Settings;
use crate::paths::DataPaths;

/// Shared state handed to every command through `tauri::State`.
pub struct AppState {
    pub paths: DataPaths,
    pub settings: Mutex<Settings>,
}

impl AppState {
    pub fn new(paths: DataPaths, settings: Settings) -> Self {
        Self { paths, settings: Mutex::new(settings) }
    }

    pub fn settings(&self) -> Settings {
        self.settings.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }
}
