use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::Serialize;

use crate::error::{AppError, AppResult};
use crate::paths::DataPaths;

use super::manifest::{destination_path, file_sha256, Manifest, ManifestFile};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyProgress {
    pub percent: u8,
    pub checked_files: usize,
    pub total_files: usize,
}

/// Full content check: recomputes SHA-256 of every file listed in the manifest and returns
/// those that are missing, have a different size, or have a mismatched hash.
pub async fn verify_all<F>(
    manifest: Manifest,
    paths: DataPaths,
    cancel: Arc<AtomicBool>,
    on_progress: F,
) -> AppResult<Vec<ManifestFile>>
where
    F: Fn(VerifyProgress) + Send + Sync + 'static,
{
    tokio::task::spawn_blocking(move || {
        let mc_dir = paths.minecraft_dir();
        let total_files = manifest.files.len();
        let total_bytes: u64 = manifest.files.iter().map(|f| f.size).sum();
        let mut done_bytes = 0u64;
        let mut last_percent = 255u8;
        let mut bad = Vec::new();

        for (idx, entry) in manifest.files.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err(AppError::msg("Verificación cancelada por el usuario."));
            }

            let local = destination_path(&mc_dir, &entry.path);
            let ok = std::fs::metadata(&local)
                .map(|m| m.is_file() && m.len() == entry.size)
                .unwrap_or(false)
                && file_sha256(&local)
                    .map(|h| h == entry.sha256)
                    .unwrap_or(false);

            if !ok {
                bad.push(entry.clone());
            }

            done_bytes += entry.size;
            let percent = if total_bytes > 0 {
                ((done_bytes * 100) / total_bytes).min(100) as u8
            } else {
                100
            };
            if percent != last_percent || idx + 1 == total_files {
                last_percent = percent;
                on_progress(VerifyProgress {
                    percent,
                    checked_files: idx + 1,
                    total_files,
                });
            }
        }

        Ok(bad)
    })
    .await
    .map_err(|e| AppError::msg(format!("Error interno al verificar archivos: {e}")))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[tokio::test]
    async fn detects_missing_and_corrupted_files() {
        let root = std::env::temp_dir().join(format!("plomo-verify-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = DataPaths {
            root: PathBuf::from(&root),
            portable: false,
        };
        paths.ensure().unwrap();

        let good_path = destination_path(&paths.minecraft_dir(), "mods/good.jar");
        let bad_path = destination_path(&paths.minecraft_dir(), "mods/bad.jar");
        std::fs::create_dir_all(good_path.parent().unwrap()).unwrap();
        std::fs::write(&good_path, b"good-content").unwrap();
        std::fs::write(&bad_path, b"corrupted").unwrap();

        let good_sha = file_sha256(&good_path).unwrap();

        let manifest = Manifest {
            schema: 1,
            pack: "PLOMO".into(),
            version: "2.0.0-alpha1".into(),
            channel: Some("alpha".into()),
            minecraft: "1.21.1".into(),
            forge: None,
            neoforge: Some("21.1.268".into()),
            java: 21,
            mmc_pack: serde_json::json!({"formatVersion": 1, "components": [{"uid": "net.minecraft", "version": "1.21.1"}]}),
            base_url: "https://cdn.playplomo.com/files-alpha/".into(),
            files: vec![
                ManifestFile { path: "mods/good.jar".into(), size: 12, sha256: good_sha },
                ManifestFile { path: "mods/bad.jar".into(), size: 9, sha256: "0".repeat(64) },
                ManifestFile { path: "mods/missing.jar".into(), size: 20, sha256: "1".repeat(64) },
            ],
        };

        let mismatches = verify_all(manifest, paths, Arc::new(AtomicBool::new(false)), |_| {})
            .await
            .unwrap();
        let names: Vec<&str> = mismatches.iter().map(|m| m.path.as_str()).collect();
        assert_eq!(names, vec!["mods/bad.jar", "mods/missing.jar"]);

        let _ = std::fs::remove_dir_all(&root);
    }
}
