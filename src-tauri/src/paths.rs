use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager};

use crate::error::AppResult;

/// Name of the single managed instance.
pub const INSTANCE_NAME: &str = "PLOMO";

/// Every folder the launcher writes to.
///
/// - Windows: `%LOCALAPPDATA%\com.playplomo.launcher\` (the NSIS uninstaller's "delete app data" option removes it).
///   Portable mode: if `portable.txt` sits next to the executable, everything lives next to it instead.
/// - macOS:   `~/Library/Application Support/com.playplomo.launcher/`.
#[derive(Debug, Clone)]
pub struct DataPaths {
    pub root: PathBuf,
    pub portable: bool,
}

#[allow(dead_code)]
impl DataPaths {
    pub fn resolve(app: &AppHandle) -> AppResult<Self> {
        if let Some(root) = portable_root() {
            return Ok(Self { root, portable: true });
        }
        Ok(Self { root: app.path().app_local_data_dir()?, portable: false })
    }

    /// Root folder of the managed instance (holds `mmc-pack.json`-like metadata and `.plomo/`).
    pub fn instance_dir(&self) -> PathBuf {
        self.root.join("instances").join(INSTANCE_NAME)
    }

    /// Game directory passed to Minecraft (`--gameDir`): mods, config, saves...
    pub fn minecraft_dir(&self) -> PathBuf {
        self.instance_dir().join("minecraft")
    }

    /// Launcher bookkeeping for the instance: installed manifest, manifest caches and ETags.
    pub fn plomo_state_dir(&self) -> PathBuf {
        self.instance_dir().join(".plomo")
    }

    /// Java runtimes downloaded by the launcher (java-17, java-21).
    pub fn runtime_dir(&self) -> PathBuf {
        self.root.join("runtime")
    }

    /// Shared Minecraft libraries and assets.
    pub fn libraries_dir(&self) -> PathBuf {
        self.root.join("libraries")
    }

    pub fn assets_dir(&self) -> PathBuf {
        self.root.join("assets")
    }

    /// Cached copies of https://cdn.playplomo.com/meta/v1/.
    pub fn meta_cache_dir(&self) -> PathBuf {
        self.root.join("cache").join("meta")
    }

    pub fn settings_file(&self) -> PathBuf {
        self.root.join("settings.json")
    }

    /// Creates the folders that must exist from the first start.
    pub fn ensure(&self) -> AppResult<()> {
        std::fs::create_dir_all(&self.root)?;
        std::fs::create_dir_all(self.minecraft_dir())?;
        Ok(())
    }
}

#[cfg(target_os = "windows")]
fn portable_root() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    is_portable_dir(dir).then(|| dir.to_path_buf())
}

// On macOS the executable lives inside the .app bundle, which must stay read-only: no portable mode.
#[cfg(not(target_os = "windows"))]
fn portable_root() -> Option<PathBuf> {
    None
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn is_portable_dir(dir: &Path) -> bool {
    dir.join("portable.txt").is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> DataPaths {
        DataPaths { root: PathBuf::from("root"), portable: false }
    }

    #[test]
    fn instance_layout_matches_v1() {
        let paths = sample();
        assert_eq!(paths.minecraft_dir(), PathBuf::from("root").join("instances").join("PLOMO").join("minecraft"));
        assert_eq!(paths.plomo_state_dir(), PathBuf::from("root").join("instances").join("PLOMO").join(".plomo"));
    }

    #[test]
    fn portable_marker_is_detected() {
        let dir = std::env::temp_dir().join(format!("plomo-portable-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!is_portable_dir(&dir));
        std::fs::write(dir.join("portable.txt"), "").unwrap();
        assert!(is_portable_dir(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
