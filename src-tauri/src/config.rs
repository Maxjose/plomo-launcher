use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::AppResult;

pub const MIN_MEMORY_MB: u32 = 2048;
pub const MAX_MEMORY_MB: u32 = 32768;
const MEMORY_STEP_MB: u32 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Es,
    En,
}

/// Persistent launcher settings, stored as `settings.json` in the data root.
/// Unknown or missing fields fall back to their defaults, so older files keep working.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub language: Language,
    /// Maximum Java heap (-Xmx) in MiB.
    pub memory_mb: u32,
    /// Reads manifest-alpha.json instead of manifest.json.
    pub alpha_channel: bool,
    /// Identifier of the account used to play (phase 3).
    pub active_account: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { language: Language::Es, memory_mb: 4096, alpha_channel: false, active_account: None }
    }
}

impl Settings {
    /// Reads the settings file; a missing or damaged file gives the defaults (and is logged), never an error.
    pub fn load(path: &Path) -> Self {
        match std::fs::read(path) {
            Ok(bytes) => match serde_json::from_slice::<Settings>(&bytes) {
                Ok(settings) => settings.sanitized(),
                Err(error) => {
                    log::warn!("settings.json no es válido ({error}); se usan los valores por defecto");
                    Self::default()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => {
                log::warn!("No se pudo leer settings.json ({error}); se usan los valores por defecto");
                Self::default()
            }
        }
    }

    /// Writes the settings atomically: a crash mid-write never leaves a half-written file behind.
    pub fn save(&self, path: &Path) -> AppResult<()> {
        let bytes = serde_json::to_vec_pretty(self)?;
        write_atomic(path, &bytes)
    }

    /// Keeps values inside the ranges the interface offers.
    pub fn sanitized(mut self) -> Self {
        let memory = self.memory_mb.clamp(MIN_MEMORY_MB, MAX_MEMORY_MB);
        self.memory_mb = (memory / MEMORY_STEP_MB) * MEMORY_STEP_MB;
        self
    }
}

/// Writes `bytes` to a temporary file next to `path`, then renames it over `path`.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("plomo-config-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("settings.json")
    }

    #[test]
    fn memory_is_clamped_and_rounded() {
        let low = Settings { memory_mb: 100, ..Settings::default() }.sanitized();
        assert_eq!(low.memory_mb, MIN_MEMORY_MB);
        let high = Settings { memory_mb: 999_999, ..Settings::default() }.sanitized();
        assert_eq!(high.memory_mb, MAX_MEMORY_MB);
        let odd = Settings { memory_mb: 5000, ..Settings::default() }.sanitized();
        assert_eq!(odd.memory_mb, 4864);
    }

    #[test]
    fn save_and_load_round_trip() {
        let path = temp_file("roundtrip");
        let settings = Settings { language: Language::En, memory_mb: 6144, alpha_channel: true, active_account: None };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), settings);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn damaged_or_partial_files_fall_back_to_defaults() {
        let path = temp_file("damaged");
        std::fs::write(&path, b"{ not json").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        std::fs::write(&path, br#"{ "alphaChannel": true }"#).unwrap();
        let partial = Settings::load(&path);
        assert!(partial.alpha_channel);
        assert_eq!(partial.memory_mb, Settings::default().memory_mb);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
