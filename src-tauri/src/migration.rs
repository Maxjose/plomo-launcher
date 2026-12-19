use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::{AppError, AppResult};
use crate::paths::DataPaths;

const V1_USER_ITEMS: &[&str] = &[
    "saves",
    "screenshots",
    "options.txt",
    "optionsof.txt",
    "servers.dat",
];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct V1MigrationInfo {
    pub available: bool,
    pub source_dir: Option<String>,
    pub items: Vec<String>,
    pub already_migrated: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationOutcome {
    pub copied_files: usize,
    pub skipped_files: usize,
}

#[cfg(target_os = "windows")]
fn default_v1_minecraft_dir() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let candidate = PathBuf::from(local)
        .join("Programs")
        .join("PLOMO")
        .join("instances")
        .join("PLOMO")
        .join("minecraft");
    candidate.is_dir().then_some(candidate)
}

#[cfg(not(target_os = "windows"))]
fn default_v1_minecraft_dir() -> Option<PathBuf> {
    None
}

pub fn detect_v1(paths: &DataPaths) -> V1MigrationInfo {
    let marker = paths.plomo_state_dir().join("v1-migrated");
    let already_migrated = marker.is_file();

    let Some(src) = default_v1_minecraft_dir() else {
        return V1MigrationInfo {
            available: false,
            source_dir: None,
            items: Vec::new(),
            already_migrated,
        };
    };

    let items: Vec<String> = V1_USER_ITEMS
        .iter()
        .filter(|name| src.join(name).exists())
        .map(|s| (*s).to_string())
        .collect();

    V1MigrationInfo {
        available: !items.is_empty() && !already_migrated,
        source_dir: Some(src.display().to_string()),
        items,
        already_migrated,
    }
}

fn copy_missing_recursive(
    src: &Path,
    dst: &Path,
    copied: &mut usize,
    skipped: &mut usize,
) -> AppResult<()> {
    if src.is_file() {
        if dst.exists() {
            *skipped += 1;
            return Ok(());
        }
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(src, dst)?;
        *copied += 1;
        return Ok(());
    }

    if src.is_dir() {
        std::fs::create_dir_all(dst)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            let name = entry.file_name();
            copy_missing_recursive(&entry.path(), &dst.join(name), copied, skipped)?;
        }
    }
    Ok(())
}

/// Copies player-owned data (saves, screenshots, options.txt, servers.dat) from a v1
/// installation into v2 without overwriting existing files in v2.
pub fn import_from_v1(paths: &DataPaths) -> AppResult<MigrationOutcome> {
    let src = default_v1_minecraft_dir().ok_or_else(|| {
        AppError::msg("No se encontró una instalación anterior de PLOMO v1.")
    })?;
    import_from_dir(&src, paths)
}

pub fn import_from_dir(src: &Path, paths: &DataPaths) -> AppResult<MigrationOutcome> {
    let dst = paths.minecraft_dir();
    std::fs::create_dir_all(&dst)?;
    let mut copied = 0usize;
    let mut skipped = 0usize;

    for name in V1_USER_ITEMS {
        let item_src = src.join(name);
        if item_src.exists() {
            copy_missing_recursive(&item_src, &dst.join(name), &mut copied, &mut skipped)?;
        }
    }

    let state_dir = paths.plomo_state_dir();
    std::fs::create_dir_all(&state_dir)?;
    std::fs::write(state_dir.join("v1-migrated"), b"ok")?;

    Ok(MigrationOutcome {
        copied_files: copied,
        skipped_files: skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_user_files_without_overwriting_existing() {
        let base = std::env::temp_dir().join(format!("plomo-mig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("v1");
        let dst_root = base.join("v2");
        let paths = DataPaths {
            root: dst_root.clone(),
            portable: false,
        };
        paths.ensure().unwrap();

        std::fs::create_dir_all(src.join("saves").join("world1")).unwrap();
        std::fs::write(src.join("saves").join("world1").join("level.dat"), b"world").unwrap();
        std::fs::write(src.join("options.txt"), b"v1-options").unwrap();
        std::fs::write(src.join("ignored.txt"), b"should-not-copy").unwrap();

        // Pre-existing options.txt in v2 must NOT be overwritten.
        std::fs::write(paths.minecraft_dir().join("options.txt"), b"v2-options").unwrap();

        let outcome = import_from_dir(&src, &paths).unwrap();
        assert_eq!(outcome.copied_files, 1);
        assert_eq!(outcome.skipped_files, 1);
        assert!(paths.minecraft_dir().join("saves").join("world1").join("level.dat").is_file());
        assert_eq!(
            std::fs::read(paths.minecraft_dir().join("options.txt")).unwrap(),
            b"v2-options"
        );
        assert!(!paths.minecraft_dir().join("ignored.txt").exists());
        assert!(paths.plomo_state_dir().join("v1-migrated").is_file());

        let _ = std::fs::remove_dir_all(&base);
    }
}
