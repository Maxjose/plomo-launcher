use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::sync::Semaphore;
use url::Url;

use crate::config::write_atomic;
use crate::error::{AppError, AppResult};
use crate::paths::DataPaths;

use super::manifest::{
    destination_path, file_sha256, read_installed_manifest, validate_path, Manifest, ManifestFile,
};

pub const PARALLEL_DOWNLOADS: usize = 16;
const MAX_ATTEMPTS: u32 = 4;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub completed_bytes: u64,
    pub total_bytes: u64,
    pub completed_files: usize,
    pub total_files: usize,
    pub speed_bps: u64,
}

fn build_file_url(base_url: &str, entry: &ManifestFile) -> AppResult<Url> {
    let mut url = Url::parse(base_url)
        .map_err(|_| AppError::msg("La dirección base de descarga no es válida."))?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| AppError::msg("La URL base no soporta segmentos de ruta."))?;
        segments.pop_if_empty();
        for part in entry.path.split('/') {
            segments.push(part);
        }
    }
    let tag = &entry.sha256[..16.min(entry.sha256.len())];
    url.set_query(Some(&format!("v={tag}")));
    Ok(url)
}

async fn download_one(
    client: &reqwest::Client,
    base_url: &str,
    mc_dir: &Path,
    entry: &ManifestFile,
    bytes_counter: &AtomicU64,
    cancel: &AtomicBool,
) -> AppResult<()> {
    let target = destination_path(mc_dir, &entry.path);
    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let url = build_file_url(base_url, entry)?;
    let mut last_error = String::new();

    for attempt in 1..=MAX_ATTEMPTS {
        if cancel.load(Ordering::Relaxed) {
            return Err(AppError::msg("Descarga cancelada por el usuario."));
        }

        let tmp_path = {
            let mut os = target.as_os_str().to_owned();
            os.push(format!(".plomo.{attempt}.tmp"));
            std::path::PathBuf::from(os)
        };

        let mut received_this_attempt = 0u64;
        let attempt_res: AppResult<()> = async {
            let response = client
                .get(url.clone())
                .send()
                .await
                .map_err(|e| AppError::msg(format!("Falló la descarga de {}: {e}", entry.path)))?;

            if !response.status().is_success() {
                return Err(AppError::msg(format!(
                    "Error HTTP {} descargando {}",
                    response.status().as_u16(),
                    entry.path
                )));
            }

            let mut file = tokio::fs::File::create(&tmp_path).await?;
            let mut hasher = Sha256::new();
            let mut stream = response.bytes_stream();

            while let Some(item) = stream.next().await {
                if cancel.load(Ordering::Relaxed) {
                    return Err(AppError::msg("Descarga cancelada por el usuario."));
                }
                let chunk = item.map_err(|e| {
                    AppError::msg(format!("Error de red leyendo {}: {e}", entry.path))
                })?;
                file.write_all(&chunk).await?;
                hasher.update(&chunk);
                let len = chunk.len() as u64;
                received_this_attempt += len;
                bytes_counter.fetch_add(len, Ordering::Relaxed);
            }

            file.flush().await?;
            drop(file);

            let digest = hex::encode(hasher.finalize());
            if received_this_attempt != entry.size || digest != entry.sha256 {
                return Err(AppError::msg(format!(
                    "La verificación SHA-256 de {} falló.",
                    entry.path
                )));
            }

            // On Windows, rename fails if target exists in some cases; remove_file fallback handles it cleanly.
            if let Err(err) = tokio::fs::rename(&tmp_path, &target).await {
                let _ = tokio::fs::remove_file(&target).await;
                tokio::fs::rename(&tmp_path, &target)
                    .await
                    .map_err(|_| AppError::Io(err))?;
            }
            Ok(())
        }
        .await;

        match attempt_res {
            Ok(()) => return Ok(()),
            Err(err) => {
                let _ = tokio::fs::remove_file(&tmp_path).await;
                if received_this_attempt > 0 {
                    bytes_counter.fetch_sub(received_this_attempt, Ordering::Relaxed);
                }
                if cancel.load(Ordering::Relaxed) {
                    return Err(AppError::msg("Descarga cancelada por el usuario."));
                }
                last_error = err.to_string();
                log::warn!(
                    "PLOMO retry {attempt}/{MAX_ATTEMPTS} {}: {last_error}",
                    entry.path
                );
                if attempt < MAX_ATTEMPTS {
                    tokio::time::sleep(Duration::from_secs(attempt as u64)).await;
                }
            }
        }
    }

    Err(AppError::msg(last_error))
}

pub async fn install_pending<F>(
    manifest: &Manifest,
    manifest_bytes: &[u8],
    pending: Vec<ManifestFile>,
    paths: &DataPaths,
    cancel: Arc<AtomicBool>,
    on_progress: F,
) -> AppResult<()>
where
    F: Fn(DownloadProgress) + Send + Sync + 'static,
{
    let total_files = pending.len();
    let total_bytes: u64 = pending.iter().map(|f| f.size).sum();

    let completed_bytes = Arc::new(AtomicU64::new(0));
    let completed_files = Arc::new(AtomicUsize::new(0));
    let on_progress = Arc::new(on_progress);

    on_progress(DownloadProgress {
        completed_bytes: 0,
        total_bytes,
        completed_files: 0,
        total_files,
        speed_bps: 0,
    });

    if !pending.is_empty() {
        // HTTP/1.1 avoids Cloudflare resetting multiplexed HTTP/2 streams under 16 parallel downloads.
        let client = reqwest::Client::builder()
            .http1_only()
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(PARALLEL_DOWNLOADS)
            .user_agent("PLOMO-Launcher/2")
            .build()
            .map_err(|e| AppError::msg(format!("No se pudo crear el cliente HTTP: {e}")))?;

        let started = Instant::now();
        let done_flag = Arc::new(AtomicBool::new(false));

        // Throttled progress reporter (~10 updates/sec).
        let ticker_done = Arc::clone(&done_flag);
        let ticker_bytes = Arc::clone(&completed_bytes);
        let ticker_files = Arc::clone(&completed_files);
        let ticker_cb = Arc::clone(&on_progress);
        let ticker = tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_millis(120));
            while !ticker_done.load(Ordering::Relaxed) {
                interval.tick().await;
                let done = ticker_bytes.load(Ordering::Relaxed).min(total_bytes);
                let elapsed = started.elapsed().as_secs_f64().max(0.1);
                ticker_cb(DownloadProgress {
                    completed_bytes: done,
                    total_bytes,
                    completed_files: ticker_files.load(Ordering::Relaxed),
                    total_files,
                    speed_bps: (done as f64 / elapsed) as u64,
                });
            }
        });

        let sem = Arc::new(Semaphore::new(PARALLEL_DOWNLOADS));
        let mc_dir = Arc::new(paths.minecraft_dir());
        let base_url = Arc::new(manifest.base_url.clone());
        let first_error = Arc::new(tokio::sync::Mutex::new(None::<AppError>));

        let mut handles = Vec::with_capacity(pending.len());
        for entry in pending {
            let sem = Arc::clone(&sem);
            let client = client.clone();
            let mc_dir = Arc::clone(&mc_dir);
            let base_url = Arc::clone(&base_url);
            let bytes_counter = Arc::clone(&completed_bytes);
            let files_counter = Arc::clone(&completed_files);
            let cancel = Arc::clone(&cancel);
            let first_error = Arc::clone(&first_error);

            handles.push(tokio::spawn(async move {
                let _permit = match sem.acquire_owned().await {
                    Ok(p) => p,
                    Err(_) => return,
                };
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                match download_one(&client, &base_url, &mc_dir, &entry, &bytes_counter, &cancel)
                    .await
                {
                    Ok(()) => {
                        files_counter.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(err) => {
                        cancel.store(true, Ordering::Relaxed);
                        let mut guard = first_error.lock().await;
                        if guard.is_none() {
                            *guard = Some(err);
                        }
                    }
                }
            }));
        }

        for h in handles {
            let _ = h.await;
        }

        done_flag.store(true, Ordering::Relaxed);
        let _ = ticker.await;

        if let Some(err) = first_error.lock().await.take() {
            return Err(err);
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(AppError::msg("Descarga cancelada por el usuario."));
        }
    }

    on_progress(DownloadProgress {
        completed_bytes: total_bytes,
        total_bytes,
        completed_files: total_files,
        total_files,
        speed_bps: 0,
    });

    finalize_install(manifest, manifest_bytes, paths)
}

/// Writes `mmc-pack.json`, removes obsolete managed files ONLY when their local SHA-256 still
/// matches the previous manifest (protecting user modifications), and persists `installed-manifest.json`.
pub fn finalize_install(
    manifest: &Manifest,
    manifest_bytes: &[u8],
    paths: &DataPaths,
) -> AppResult<()> {
    let mmc_bytes = serde_json::to_vec_pretty(&manifest.mmc_pack)?;
    write_atomic(&paths.instance_dir().join("mmc-pack.json"), &mmc_bytes)?;

    if let Some(previous) = read_installed_manifest(paths) {
        let current_set: HashSet<String> = manifest
            .files
            .iter()
            .map(|f| f.path.to_lowercase())
            .collect();
        let mc_dir = paths.minecraft_dir();
        for old in previous.files {
            if validate_path(&old.path) && !current_set.contains(&old.path.to_lowercase()) {
                let target = destination_path(&mc_dir, &old.path);
                if target.is_file() {
                    if let Ok(local_hash) = file_sha256(&target) {
                        if local_hash == old.sha256 {
                            let _ = std::fs::remove_file(&target);
                        }
                    }
                }
            }
        }
    }

    write_atomic(
        &paths.plomo_state_dir().join("installed-manifest.json"),
        manifest_bytes,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_url_encodes_spaces_and_appends_hash_query() {
        let entry = ManifestFile {
            path: "mods/My Mod 1.0.jar".into(),
            size: 100,
            sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into(),
        };
        let url = build_file_url("https://cdn.playplomo.com/files-alpha/", &entry).unwrap();
        assert_eq!(
            url.as_str(),
            "https://cdn.playplomo.com/files-alpha/mods/My%20Mod%201.0.jar?v=0123456789abcdef"
        );
    }

    #[test]
    fn finalize_removes_only_unmodified_obsolete_files() {
        let root = std::env::temp_dir().join(format!("plomo-finalize-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = DataPaths {
            root: root.clone(),
            portable: false,
        };
        paths.ensure().unwrap();

        let untouched = destination_path(&paths.minecraft_dir(), "mods/old-untouched.jar");
        let modified = destination_path(&paths.minecraft_dir(), "mods/old-modified.jar");
        std::fs::create_dir_all(untouched.parent().unwrap()).unwrap();
        std::fs::write(&untouched, b"original-bytes").unwrap();
        std::fs::write(&modified, b"user-edited-bytes").unwrap();

        let untouched_sha = file_sha256(&untouched).unwrap();
        let old_modified_sha = "f".repeat(64);

        write_atomic(
            &paths.plomo_state_dir().join("installed-manifest.json"),
            &serde_json::to_vec(&serde_json::json!({
                "version": "1.0",
                "files": [
                    {"path": "mods/old-untouched.jar", "size": 14, "sha256": untouched_sha},
                    {"path": "mods/old-modified.jar", "size": 17, "sha256": old_modified_sha}
                ]
            }))
            .unwrap(),
        )
        .unwrap();

        let new_manifest = Manifest {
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
            files: vec![],
        };
        let bytes = serde_json::to_vec(&new_manifest).unwrap();

        finalize_install(&new_manifest, &bytes, &paths).unwrap();

        assert!(!untouched.exists(), "unmodified obsolete file should be removed");
        assert!(modified.exists(), "user-modified file must be preserved");
        assert!(paths.instance_dir().join("mmc-pack.json").is_file());

        let _ = std::fs::remove_dir_all(&root);
    }
}
