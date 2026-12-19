use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use sha1::{Digest, Sha1};
use tokio::sync::Semaphore;

use crate::error::{AppError, AppResult};
use crate::paths::DataPaths;

use super::meta::fetch_meta_file;

const JAVA_PARALLEL_DOWNLOADS: usize = 16;

#[derive(Debug, Deserialize)]
struct JavaMetaFile {
    runtimes: Vec<JavaRuntimeEntry>,
}

#[derive(Debug, Deserialize)]
struct JavaRuntimeEntry {
    #[serde(rename = "downloadType")]
    download_type: String,
    #[serde(rename = "runtimeOS")]
    runtime_os: String,
    url: String,
    checksum: Option<JavaChecksum>,
}

#[derive(Debug, Deserialize)]
struct JavaChecksum {
    hash: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Debug, Deserialize)]
struct MojangJavaManifest {
    files: HashMap<String, MojangJavaFileEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum MojangJavaFileEntry {
    Directory,
    File {
        downloads: MojangJavaDownloads,
        #[serde(default)]
        executable: bool,
    },
    Link {
        target: String,
    },
}

#[derive(Debug, Deserialize)]
struct MojangJavaDownloads {
    raw: MojangJavaRaw,
}

#[derive(Debug, Deserialize)]
struct MojangJavaRaw {
    sha1: String,
    size: u64,
    url: String,
}

pub fn current_java_runtime_os() -> &'static str {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "windows-x64"
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        "windows-arm64"
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "mac-os-arm64"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "mac-os-x64"
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "linux"
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        "linux-arm64"
    }
}

fn sha1_file(path: &Path) -> AppResult<String> {
    let bytes = std::fs::read(path)?;
    Ok(hex::encode(Sha1::digest(&bytes)))
}

fn find_java_executable(runtime_root: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let candidates = [
        runtime_root.join("bin").join("javaw.exe"),
        runtime_root.join("bin").join("java.exe"),
    ];

    #[cfg(target_os = "macos")]
    let candidates = [
        runtime_root
            .join("jre.bundle")
            .join("Contents")
            .join("Home")
            .join("bin")
            .join("java"),
        runtime_root.join("bin").join("java"),
    ];

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let candidates = [runtime_root.join("bin").join("java")];

    candidates.into_iter().find(|p| p.is_file())
}

/// Ensures Java `major` (17 or 21) is installed under `<data_root>/runtime/java-<major>/`
/// using the official Mojang JRE manifest referenced by `cdn.playplomo.com/meta/v1/net.minecraft.java/`.
pub async fn ensure_java<F>(
    paths: &DataPaths,
    major: u32,
    on_progress: F,
) -> AppResult<PathBuf>
where
    F: Fn(u8, String) + Send + Sync + 'static,
{
    let runtime_root = paths.runtime_dir().join(format!("java-{major}"));
    let marker = runtime_root.join(".ready");

    if marker.is_file() {
        if let Some(exe) = find_java_executable(&runtime_root) {
            on_progress(100, format!("Java {major} listo"));
            return Ok(exe);
        }
    }

    on_progress(0, format!("Consultando Java {major}..."));
    let meta_bytes = fetch_meta_file(paths, "net.minecraft.java", &format!("java{major}")).await?;
    let meta: JavaMetaFile = serde_json::from_slice(&meta_bytes)?;

    let wanted_os = current_java_runtime_os();
    let entry = meta
        .runtimes
        .iter()
        .find(|r| r.runtime_os == wanted_os && r.download_type == "manifest")
        .ok_or_else(|| {
            AppError::msg(format!(
                "No hay runtime de Java {major} disponible para {wanted_os}."
            ))
        })?;

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(45))
        .user_agent("PLOMO-Launcher/2")
        .build()
        .map_err(|e| AppError::msg(format!("Error HTTP descargando Java {major}: {e}")))?;

    let manifest_bytes = client
        .get(&entry.url)
        .send()
        .await
        .map_err(|e| AppError::msg(format!("No se pudo descargar el manifiesto de Java {major}: {e}")))?
        .error_for_status()
        .map_err(|e| AppError::msg(format!("Error HTTP en manifiesto de Java {major}: {e}")))?
        .bytes()
        .await
        .map_err(|e| AppError::msg(format!("Error leyendo manifiesto de Java {major}: {e}")))?;

    if let Some(chk) = &entry.checksum {
        if chk.kind == "sha1" && hex::encode(Sha1::digest(&manifest_bytes)) != chk.hash {
            return Err(AppError::msg(format!(
                "El manifiesto de Java {major} falló la verificación SHA-1."
            )));
        }
    }

    let manifest: MojangJavaManifest = serde_json::from_slice(&manifest_bytes)?;
    std::fs::create_dir_all(&runtime_root)?;

    let mut files_to_download: Vec<(PathBuf, MojangJavaRaw, bool)> = Vec::new();
    let mut symlinks: Vec<(PathBuf, String)> = Vec::new();

    for (rel, item) in manifest.files {
        if rel.contains("..") || rel.starts_with('/') || rel.contains('\\') {
            continue;
        }
        let mut dest = runtime_root.clone();
        for seg in rel.split('/') {
            dest.push(seg);
        }
        match item {
            MojangJavaFileEntry::Directory => {
                std::fs::create_dir_all(&dest)?;
            }
            MojangJavaFileEntry::Link { target } => {
                symlinks.push((dest, target));
            }
            MojangJavaFileEntry::File {
                downloads,
                executable,
            } => {
                let already_ok = std::fs::metadata(&dest)
                    .map(|m| m.is_file() && m.len() == downloads.raw.size)
                    .unwrap_or(false)
                    && sha1_file(&dest)
                        .map(|h| h == downloads.raw.sha1)
                        .unwrap_or(false);
                if !already_ok {
                    files_to_download.push((dest, downloads.raw, executable));
                }
            }
        }
    }

    let total = files_to_download.len();
    if total > 0 {
        on_progress(5, format!("Descargando Java {major} (0/{total})..."));
        let sem = Arc::new(Semaphore::new(JAVA_PARALLEL_DOWNLOADS));
        let done = Arc::new(AtomicUsize::new(0));
        let on_progress = Arc::new(on_progress);
        let first_err = Arc::new(tokio::sync::Mutex::new(None::<AppError>));

        let mut handles = Vec::with_capacity(total);
        for (dest, raw, executable) in files_to_download {
            let sem = Arc::clone(&sem);
            let client = client.clone();
            let done = Arc::clone(&done);
            let on_progress = Arc::clone(&on_progress);
            let first_err = Arc::clone(&first_err);

            handles.push(tokio::spawn(async move {
                let _permit = match sem.acquire_owned().await {
                    Ok(p) => p,
                    Err(_) => return,
                };
                if first_err.lock().await.is_some() {
                    return;
                }
                let res: AppResult<()> = async {
                    if let Some(parent) = dest.parent() {
                        tokio::fs::create_dir_all(parent).await?;
                    }
                    let bytes = client
                        .get(&raw.url)
                        .send()
                        .await
                        .map_err(|e| AppError::msg(format!("Error descargando Java: {e}")))?
                        .error_for_status()
                        .map_err(|e| AppError::msg(format!("Error HTTP descargando Java: {e}")))?
                        .bytes()
                        .await
                        .map_err(|e| AppError::msg(format!("Error leyendo archivo de Java: {e}")))?;

                    if bytes.len() as u64 != raw.size
                        || hex::encode(Sha1::digest(&bytes)) != raw.sha1
                    {
                        return Err(AppError::msg(format!(
                            "SHA-1 inválido en archivo de Java {}",
                            dest.display()
                        )));
                    }

                    tokio::fs::write(&dest, &bytes).await?;

                    #[cfg(unix)]
                    if executable {
                        use std::os::unix::fs::PermissionsExt;
                        let mut perms = tokio::fs::metadata(&dest).await?.permissions();
                        perms.set_mode(0o755);
                        tokio::fs::set_permissions(&dest, perms).await?;
                    }
                    #[cfg(not(unix))]
                    let _ = executable;

                    Ok(())
                }
                .await;

                match res {
                    Ok(()) => {
                        let c = done.fetch_add(1, Ordering::Relaxed) + 1;
                        if c == total || c % 8 == 0 {
                            let pct = ((c * 100) / total).min(99) as u8;
                            on_progress(pct, format!("Descargando Java {major} ({c}/{total})..."));
                        }
                    }
                    Err(err) => {
                        let mut g = first_err.lock().await;
                        if g.is_none() {
                            *g = Some(err);
                        }
                    }
                }
            }));
        }

        for h in handles {
            let _ = h.await;
        }
        let err = first_err.lock().await.take();
        if let Some(err) = err {
            return Err(err);
        }
    }

    #[cfg(unix)]
    for (dest, target) in symlinks {
        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::remove_file(&dest);
        let _ = std::os::unix::fs::symlink(&target, &dest);
    }
    #[cfg(not(unix))]
    let _ = symlinks;

    std::fs::write(&marker, b"ok")?;
    find_java_executable(&runtime_root).ok_or_else(|| {
        AppError::msg(format!(
            "Java {major} se descargó pero no se encontró el ejecutable en {}",
            runtime_root.display()
        ))
    })
}
