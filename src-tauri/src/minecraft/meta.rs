use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::config::write_atomic;
use crate::error::{AppError, AppResult};
use crate::paths::DataPaths;

pub const META_BASE_URL: &str = "https://cdn.playplomo.com/meta/v1/";

#[derive(Debug, Clone, Deserialize)]
pub struct MetaRootIndex {
    pub packages: Vec<MetaIndexEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MetaIndexEntry {
    pub uid: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MetaPackageIndex {
    #[allow(dead_code)]
    pub uid: String,
    pub versions: Vec<MetaVersionEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MetaVersionEntry {
    pub version: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MetaComponent {
    #[allow(dead_code)]
    pub uid: String,
    pub version: String,
    #[serde(default, rename = "mainClass")]
    pub main_class: Option<String>,
    #[serde(default, rename = "minecraftArguments")]
    pub minecraft_arguments: Option<String>,
    #[serde(default, rename = "+jvmArgs")]
    pub jvm_args: Vec<String>,
    #[serde(default)]
    pub requires: Vec<MetaRequirement>,
    #[serde(default)]
    pub libraries: Vec<MetaLibrary>,
    #[serde(default, rename = "mavenFiles")]
    pub maven_files: Vec<MetaLibrary>,
    #[serde(default, rename = "mainJar")]
    pub main_jar: Option<MetaLibrary>,
    #[serde(default, rename = "assetIndex")]
    pub asset_index: Option<MetaAssetIndex>,
    #[serde(default, rename = "compatibleJavaMajors")]
    pub compatible_java_majors: Vec<u32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MetaRequirement {
    pub uid: String,
    #[serde(default)]
    pub equals: Option<String>,
    #[serde(default)]
    pub suggests: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MetaLibrary {
    pub name: String,
    #[serde(default)]
    pub downloads: Option<MetaLibraryDownloads>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub rules: Vec<MetaRule>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MetaLibraryDownloads {
    #[serde(default)]
    pub artifact: Option<MetaArtifact>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MetaArtifact {
    #[serde(default)]
    pub path: Option<String>,
    pub sha1: String,
    pub size: u64,
    pub url: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MetaRule {
    pub action: String,
    #[serde(default)]
    pub os: Option<MetaRuleOs>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MetaRuleOs {
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MetaAssetIndex {
    pub id: String,
    pub sha1: String,
    pub size: u64,
    pub url: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MmcPack {
    pub components: Vec<MmcPackComponent>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MmcPackComponent {
    pub uid: String,
    pub version: String,
}

/// Resolved set of metadata documents needed to prepare and launch the PLOMO instance.
#[derive(Debug, Clone)]
pub struct ResolvedMeta {
    pub minecraft: MetaComponent,
    pub lwjgl: MetaComponent,
    pub loader: Option<MetaComponent>,
    pub java_major: u32,
}

pub fn sha256_bytes(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Converts a Maven coordinate `group:artifact:version[:classifier][@ext]` into a standard
/// relative repository path (`group/path/artifact/version/artifact-version[-classifier].ext`).
pub fn maven_coord_to_path(coord: &str) -> AppResult<String> {
    let (main, ext) = match coord.split_once('@') {
        Some((m, e)) => (m, e),
        None => (coord, "jar"),
    };
    let parts: Vec<&str> = main.split(':').collect();
    if parts.len() < 3 || parts.len() > 4 {
        return Err(AppError::msg(format!("Coordenada Maven no válida: {coord}")));
    }
    let group_path = parts[0].replace('.', "/");
    let artifact = parts[1];
    let version = parts[2];
    let filename = if parts.len() == 4 && !parts[3].is_empty() {
        format!("{artifact}-{version}-{}.{ext}", parts[3])
    } else {
        format!("{artifact}-{version}.{ext}")
    };
    Ok(format!("{group_path}/{artifact}/{version}/{filename}"))
}

/// Deduplication key `group:artifact[:classifier]` so loader/LWJGL libraries override older ones cleanly.
pub fn maven_dedup_key(coord: &str) -> String {
    let main = coord.split('@').next().unwrap_or(coord);
    let parts: Vec<&str> = main.split(':').collect();
    if parts.len() >= 4 && !parts[3].is_empty() {
        format!("{}:{}:{}", parts[0], parts[1], parts[3])
    } else if parts.len() >= 2 {
        format!("{}:{}", parts[0], parts[1])
    } else {
        coord.to_string()
    }
}

pub fn library_relative_path(lib: &MetaLibrary) -> AppResult<String> {
    if let Some(path) = lib
        .downloads
        .as_ref()
        .and_then(|d| d.artifact.as_ref())
        .and_then(|a| a.path.as_deref())
        .filter(|p| !p.is_empty())
    {
        return Ok(path.to_string());
    }
    maven_coord_to_path(&lib.name)
}

pub fn current_meta_os_names() -> &'static [&'static str] {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        &["windows"]
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        &["windows-arm64", "windows"]
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        &["osx-arm64", "osx"]
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        &["osx"]
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        &["linux"]
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        &["linux-arm64", "linux"]
    }
}

/// Evaluates Prism/Mojang library OS rules for the current platform and filters out 32-bit x86 natives on 64-bit hosts.
pub fn library_applies_to_current_os(lib: &MetaLibrary) -> bool {
    #[cfg(target_pointer_width = "64")]
    {
        let lower = lib.name.to_lowercase();
        if lower.contains("-natives-windows-x86") || lower.contains(":natives-windows-x86") {
            return false;
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        if lower.contains("natives-macos-patch") || lower.ends_with("natives-macos") {
            // Prefer natives-macos-arm64 on Apple Silicon.
            return false;
        }
    }

    if lib.rules.is_empty() {
        return true;
    }

    let os_names = current_meta_os_names();
    let mut allowed = false;
    for rule in &lib.rules {
        let matches_os = match rule.os.as_ref().and_then(|o| o.name.as_deref()) {
            None => true,
            Some(name) => os_names.contains(&name),
        };
        if matches_os {
            allowed = rule.action == "allow";
        }
    }
    allowed
}

async fn fetch_verified(
    client: &reqwest::Client,
    cache_dir: &Path,
    rel_path: &str,
    expected_sha256: Option<&str>,
) -> AppResult<Vec<u8>> {
    let local_path = cache_dir.join(rel_path);

    if let Some(expected) = expected_sha256 {
        if let Ok(bytes) = std::fs::read(&local_path) {
            if sha256_bytes(&bytes) == expected {
                return Ok(bytes);
            }
        }
    }

    let url = format!("{META_BASE_URL}{rel_path}");
    match client.get(&url).send().await {
        Ok(resp) if resp.status().is_success() => {
            let bytes = resp
                .bytes()
                .await
                .map_err(|e| AppError::msg(format!("Error leyendo {url}: {e}")))?
                .to_vec();
            if let Some(expected) = expected_sha256 {
                let got = sha256_bytes(&bytes);
                if got != expected {
                    return Err(AppError::msg(format!(
                        "SHA-256 inválido en metadatos {rel_path}"
                    )));
                }
            }
            let _ = write_atomic(&local_path, &bytes);
            Ok(bytes)
        }
        Ok(resp) => {
            // Fallback to cached copy if offline / server returned error.
            if let Ok(bytes) = std::fs::read(&local_path) {
                if expected_sha256.is_none_or(|e| sha256_bytes(&bytes) == e) {
                    return Ok(bytes);
                }
            }
            Err(AppError::msg(format!(
                "No se pudo obtener {url}: HTTP {}",
                resp.status().as_u16()
            )))
        }
        Err(err) => {
            if let Ok(bytes) = std::fs::read(&local_path) {
                if expected_sha256.is_none_or(|e| sha256_bytes(&bytes) == e) {
                    return Ok(bytes);
                }
            }
            Err(AppError::msg(format!(
                "No se pudo conectar al espejo de metadatos ({rel_path}): {err}"
            )))
        }
    }
}

pub async fn fetch_meta_file(
    paths: &DataPaths,
    uid: &str,
    version: &str,
) -> AppResult<Vec<u8>> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent("PLOMO-Launcher/2")
        .build()
        .map_err(|e| AppError::msg(format!("Error HTTP metadatos: {e}")))?;

    let cache_dir = paths.meta_cache_dir().join("v1");
    let root_bytes = fetch_verified(&client, &cache_dir, "index.json", None).await?;
    let root: MetaRootIndex = serde_json::from_slice(&root_bytes)?;

    let pkg_entry = root
        .packages
        .iter()
        .find(|p| p.uid == uid)
        .ok_or_else(|| AppError::msg(format!("Paquete de metadatos '{uid}' no encontrado.")))?;

    let pkg_bytes = fetch_verified(
        &client,
        &cache_dir,
        &format!("{uid}/index.json"),
        Some(&pkg_entry.sha256),
    )
    .await?;
    let pkg: MetaPackageIndex = serde_json::from_slice(&pkg_bytes)?;

    let ver_entry = pkg
        .versions
        .iter()
        .find(|v| v.version == version)
        .ok_or_else(|| {
            AppError::msg(format!(
                "Versión '{version}' no encontrada en metadatos '{uid}'."
            ))
        })?;

    fetch_verified(
        &client,
        &cache_dir,
        &format!("{uid}/{version}.json"),
        Some(&ver_entry.sha256),
    )
    .await
}

/// Resolves Minecraft, LWJGL3 and Forge/NeoForge metadata from `instances/PLOMO/mmc-pack.json`.
pub async fn resolve_instance_meta(paths: &DataPaths) -> AppResult<ResolvedMeta> {
    let mmc_path = paths.instance_dir().join("mmc-pack.json");
    let mmc_bytes = std::fs::read(&mmc_path).map_err(|_| {
        AppError::msg("No se encontró mmc-pack.json. Descarga o actualiza el modpack primero.")
    })?;
    let pack: MmcPack = serde_json::from_slice(&mmc_bytes)?;

    let by_uid: HashMap<&str, &str> = pack
        .components
        .iter()
        .map(|c| (c.uid.as_str(), c.version.as_str()))
        .collect();

    let mc_ver = by_uid
        .get("net.minecraft")
        .copied()
        .ok_or_else(|| AppError::msg("mmc-pack.json no especifica la versión de Minecraft."))?;

    let mc_bytes = fetch_meta_file(paths, "net.minecraft", mc_ver).await?;
    let minecraft: MetaComponent = serde_json::from_slice(&mc_bytes)?;

    let lwjgl_ver = minecraft
        .requires
        .iter()
        .find(|r| r.uid == "org.lwjgl3")
        .and_then(|r| r.suggests.as_deref().or(r.equals.as_deref()))
        .ok_or_else(|| {
            AppError::msg(format!(
                "No se pudo determinar la versión de LWJGL3 para Minecraft {mc_ver}."
            ))
        })?;

    let lwjgl_bytes = fetch_meta_file(paths, "org.lwjgl3", lwjgl_ver).await?;
    let lwjgl: MetaComponent = serde_json::from_slice(&lwjgl_bytes)?;

    let loader = if let Some(nf_ver) = by_uid.get("net.neoforged").copied() {
        let bytes = fetch_meta_file(paths, "net.neoforged", nf_ver).await?;
        Some(serde_json::from_slice::<MetaComponent>(&bytes)?)
    } else if let Some(fg_ver) = by_uid.get("net.minecraftforge").copied() {
        let bytes = fetch_meta_file(paths, "net.minecraftforge", fg_ver).await?;
        Some(serde_json::from_slice::<MetaComponent>(&bytes)?)
    } else {
        None
    };

    let java_major = minecraft
        .compatible_java_majors
        .first()
        .copied()
        .unwrap_or_else(|| if mc_ver.starts_with("1.21") { 21 } else { 17 });

    Ok(ResolvedMeta {
        minecraft,
        lwjgl,
        loader,
        java_major,
    })
}

pub fn library_disk_path(libraries_dir: &Path, lib: &MetaLibrary) -> AppResult<PathBuf> {
    let rel = library_relative_path(lib)?;
    let mut path = libraries_dir.to_path_buf();
    for seg in rel.split('/') {
        path.push(seg);
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maven_coordinates_resolve_to_expected_paths() {
        assert_eq!(
            maven_coord_to_path("com.mojang:minecraft:1.21.1:client").unwrap(),
            "com/mojang/minecraft/1.21.1/minecraft-1.21.1-client.jar"
        );
        assert_eq!(
            maven_coord_to_path("net.neoforged:neoforge:21.1.268:installer").unwrap(),
            "net/neoforged/neoforge/21.1.268/neoforge-21.1.268-installer.jar"
        );
        assert_eq!(
            maven_coord_to_path("io.github.zekerzhayard:ForgeWrapper:prism-2026-08-01").unwrap(),
            "io/github/zekerzhayard/ForgeWrapper/prism-2026-08-01/ForgeWrapper-prism-2026-08-01.jar"
        );
    }

    #[test]
    fn dedup_key_keeps_classifier_distinct() {
        assert_eq!(
            maven_dedup_key("org.lwjgl:lwjgl:3.3.3"),
            "org.lwjgl:lwjgl"
        );
        assert_eq!(
            maven_dedup_key("org.lwjgl:lwjgl:3.3.3:natives-windows"),
            "org.lwjgl:lwjgl:natives-windows"
        );
    }
}
