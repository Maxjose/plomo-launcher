use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use sha1::{Digest, Sha1};
use tokio::sync::Semaphore;

use crate::config::write_atomic;
use crate::error::{AppError, AppResult};
use crate::paths::DataPaths;

use super::meta::{
    library_applies_to_current_os, library_disk_path, library_relative_path, MetaLibrary,
    ResolvedMeta,
};

const PARALLEL_FILES: usize = 16;
const MAX_ATTEMPTS: u32 = 4;
const MOJANG_RESOURCES_URL: &str = "https://resources.download.minecraft.net";

#[derive(Debug, Clone)]
struct DownloadItem {
    url: String,
    dest: PathBuf,
    sha1: String,
    size: u64,
    label: String,
}

#[derive(Debug, Deserialize)]
struct AssetIndexFile {
    objects: HashMap<String, AssetObject>,
}

#[derive(Debug, Deserialize)]
struct AssetObject {
    hash: String,
    size: u64,
}

fn sha1_file(path: &Path) -> AppResult<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha1::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn file_matches_sha1(path: &Path, expected_size: u64, expected_sha1: &str) -> bool {
    let meta_ok = std::fs::metadata(path)
        .map(|m| m.is_file() && (expected_size == 0 || m.len() == expected_size))
        .unwrap_or(false);
    if !meta_ok {
        return false;
    }
    if expected_sha1.is_empty() {
        return true;
    }
    sha1_file(path)
        .map(|h| h == expected_sha1)
        .unwrap_or(false)
}

fn collect_library_item(libraries_dir: &Path, lib: &MetaLibrary) -> AppResult<Option<DownloadItem>> {
    let dest = library_disk_path(libraries_dir, lib)?;
    if let Some(artifact) = lib.downloads.as_ref().and_then(|d| d.artifact.as_ref()) {
        if !artifact.url.is_empty() {
            return Ok(Some(DownloadItem {
                url: artifact.url.clone(),
                dest,
                sha1: artifact.sha1.clone(),
                size: artifact.size,
                label: lib.name.clone(),
            }));
        }
    }
    if let Some(base) = lib.url.as_deref().filter(|u| !u.is_empty()) {
        let rel = library_relative_path(lib)?;
        let url = format!("{}/{}", base.trim_end_matches('/'), rel);
        return Ok(Some(DownloadItem {
            url,
            dest,
            sha1: String::new(),
            size: 0,
            label: lib.name.clone(),
        }));
    }
    Ok(None)
}

async fn download_batch<F>(
    client: &reqwest::Client,
    items: Vec<DownloadItem>,
    phase_label: String,
    on_progress: F,
) -> AppResult<()>
where
    F: Fn(u8, String) + Send + Sync + 'static,
{
    let pending: Vec<DownloadItem> = items
        .into_iter()
        .filter(|item| !file_matches_sha1(&item.dest, item.size, &item.sha1))
        .collect();

    let total = pending.len();
    if total == 0 {
        on_progress(100, format!("{phase_label} (listo)"));
        return Ok(());
    }

    on_progress(0, format!("{phase_label} (0/{total})..."));
    let sem = Arc::new(Semaphore::new(PARALLEL_FILES));
    let done = Arc::new(AtomicUsize::new(0));
    let on_progress = Arc::new(on_progress);
    let first_err = Arc::new(tokio::sync::Mutex::new(None::<AppError>));

    let mut handles = Vec::with_capacity(total);
    for item in pending {
        let sem = Arc::clone(&sem);
        let client = client.clone();
        let done = Arc::clone(&done);
        let on_progress = Arc::clone(&on_progress);
        let phase_label = phase_label.clone();
        let first_err = Arc::clone(&first_err);

        handles.push(tokio::spawn(async move {
            let _permit = match sem.acquire_owned().await {
                Ok(p) => p,
                Err(_) => return,
            };
            if first_err.lock().await.is_some() {
                return;
            }

            let mut last_err = String::new();
            let mut ok = false;

            for attempt in 1..=MAX_ATTEMPTS {
                let res: AppResult<()> = async {
                    if let Some(parent) = item.dest.parent() {
                        tokio::fs::create_dir_all(parent).await?;
                    }
                    let bytes = client
                        .get(&item.url)
                        .send()
                        .await
                        .map_err(|e| AppError::msg(format!("Error descargando {}: {e}", item.label)))?
                        .error_for_status()
                        .map_err(|e| AppError::msg(format!("HTTP error en {}: {e}", item.label)))?
                        .bytes()
                        .await
                        .map_err(|e| AppError::msg(format!("Error leyendo {}: {e}", item.label)))?;

                    if item.size > 0 && bytes.len() as u64 != item.size {
                        return Err(AppError::msg(format!(
                            "Tamaño incorrecto en {}",
                            item.label
                        )));
                    }
                    if !item.sha1.is_empty() && hex::encode(Sha1::digest(&bytes)) != item.sha1 {
                        return Err(AppError::msg(format!("SHA-1 inválido en {}", item.label)));
                    }

                    write_atomic(&item.dest, &bytes)?;
                    Ok(())
                }
                .await;

                match res {
                    Ok(()) => {
                        ok = true;
                        break;
                    }
                    Err(err) => {
                        last_err = err.to_string();
                        if attempt < MAX_ATTEMPTS {
                            tokio::time::sleep(Duration::from_secs(attempt as u64)).await;
                        }
                    }
                }
            }

            if ok {
                let c = done.fetch_add(1, Ordering::Relaxed) + 1;
                if c == total || c % 10 == 0 {
                    let pct = ((c * 100) / total).min(99) as u8;
                    on_progress(pct, format!("{phase_label} ({c}/{total})..."));
                }
            } else {
                let mut g = first_err.lock().await;
                if g.is_none() {
                    *g = Some(AppError::msg(last_err));
                }
            }
        }));
    }

    for h in handles {
        let _ = h.await;
    }

    if let Some(err) = first_err.lock().await.take() {
        return Err(err);
    }
    on_progress(100, format!("{phase_label} (listo)"));
    Ok(())
}

/// Ensures Minecraft client JAR, all required libraries + Forge/NeoForge mavenFiles,
/// and all Mojang assets are downloaded and verified under `libraries/` and `assets/`.
pub async fn ensure_libraries_and_assets<F>(
    meta: &ResolvedMeta,
    paths: &DataPaths,
    on_progress: F,
) -> AppResult<()>
where
    F: Fn(&'static str, u8, String) + Send + Sync + 'static,
{
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(45))
        .pool_max_idle_per_host(PARALLEL_FILES)
        .user_agent("PLOMO-Launcher/2")
        .build()
        .map_err(|e| AppError::msg(format!("Error HTTP librerías/assets: {e}")))?;

    let libs_dir = paths.libraries_dir();
    let mut seen_dests = HashSet::new();
    let mut lib_items = Vec::new();

    let mut push_lib = |lib: &MetaLibrary, check_rules: bool| -> AppResult<()> {
        if check_rules && !library_applies_to_current_os(lib) {
            return Ok(());
        }
        if let Some(item) = collect_library_item(&libs_dir, lib)? {
            if seen_dests.insert(item.dest.clone()) {
                lib_items.push(item);
            }
        }
        Ok(())
    };

    if let Some(main_jar) = &meta.minecraft.main_jar {
        push_lib(main_jar, false)?;
    }
    for lib in &meta.minecraft.libraries {
        push_lib(lib, true)?;
    }
    for lib in &meta.lwjgl.libraries {
        push_lib(lib, true)?;
    }
    if let Some(loader) = &meta.loader {
        for lib in &loader.libraries {
            push_lib(lib, true)?;
        }
        for lib in &loader.maven_files {
            push_lib(lib, false)?;
        }
    }

    let on_progress = Arc::new(on_progress);
    {
        let cb = Arc::clone(&on_progress);
        download_batch(
            &client,
            lib_items,
            "Descargando librerías de Minecraft".into(),
            move |pct, detail| cb("libraries", pct, detail),
        )
        .await?;
    }

    // Assets index & objects
    if let Some(asset_idx) = &meta.minecraft.asset_index {
        let index_path = paths
            .assets_dir()
            .join("indexes")
            .join(format!("{}.json", asset_idx.id));

        if !file_matches_sha1(&index_path, asset_idx.size, &asset_idx.sha1) {
            on_progress("assets", 0, "Descargando índice de recursos...".into());
            let bytes = client
                .get(&asset_idx.url)
                .send()
                .await
                .map_err(|e| AppError::msg(format!("Error descargando índice de assets: {e}")))?
                .error_for_status()
                .map_err(|e| AppError::msg(format!("HTTP error en índice de assets: {e}")))?
                .bytes()
                .await
                .map_err(|e| AppError::msg(format!("Error leyendo índice de assets: {e}")))?;

            if hex::encode(Sha1::digest(&bytes)) != asset_idx.sha1 {
                return Err(AppError::msg("El índice de assets falló la verificación SHA-1."));
            }
            write_atomic(&index_path, &bytes)?;
        }

        let index_bytes = std::fs::read(&index_path)?;
        let parsed: AssetIndexFile = serde_json::from_slice(&index_bytes)?;
        let objects_dir = paths.assets_dir().join("objects");

        let mut seen_hashes = HashSet::with_capacity(parsed.objects.len());
        let mut asset_items = Vec::with_capacity(parsed.objects.len());
        for obj in parsed.objects.into_values() {
            if obj.hash.len() < 2 || !seen_hashes.insert(obj.hash.clone()) {
                continue;
            }
            let prefix = &obj.hash[..2];
            let dest = objects_dir.join(prefix).join(&obj.hash);
            let url = format!("{MOJANG_RESOURCES_URL}/{prefix}/{}", obj.hash);
            asset_items.push(DownloadItem {
                url,
                dest,
                sha1: obj.hash,
                size: obj.size,
                label: "asset".into(),
            });
        }

        let cb = Arc::clone(&on_progress);
        download_batch(
            &client,
            asset_items,
            "Descargando recursos de Minecraft".into(),
            move |pct, detail| cb("assets", pct, detail),
        )
        .await?;
    }

    Ok(())
}
