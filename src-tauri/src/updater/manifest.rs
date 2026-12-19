use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::header::{ETAG, IF_NONE_MATCH};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

use crate::config::write_atomic;
use crate::error::{AppError, AppResult};
use crate::paths::DataPaths;

pub const RELEASE_MANIFEST_URL: &str = "https://cdn.playplomo.com/manifest.json";
pub const ALPHA_MANIFEST_URL: &str = "https://cdn.playplomo.com/manifest-alpha.json";

const PRESERVED_TOP_DIRS: &[&str] = &[
    "saves",
    "screenshots",
    "logs",
    "crash-reports",
    "options.txt",
    "optionsof.txt",
    "usercache.json",
    "servers.dat",
    "servers.dat_old",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    pub pack: String,
    pub version: String,
    #[serde(default)]
    pub channel: Option<String>,
    pub minecraft: String,
    #[serde(default)]
    pub forge: Option<String>,
    #[serde(default)]
    pub neoforge: Option<String>,
    pub java: u32,
    pub mmc_pack: serde_json::Value,
    pub base_url: String,
    pub files: Vec<ManifestFile>,
}

#[derive(Debug, Clone)]
pub struct InstalledInfo {
    pub version: String,
    pub channel: Option<String>,
    pub files: Vec<ManifestFile>,
}

#[derive(Debug, Clone)]
pub struct UpdatePlan {
    pub pending: Vec<ManifestFile>,
    pub total_bytes: u64,
    pub is_installed: bool,
    pub is_current: bool,
}

impl Manifest {
    pub fn parse_and_validate(bytes: &[u8]) -> AppResult<Self> {
        let manifest: Manifest = serde_json::from_slice(bytes)
            .map_err(|_| AppError::msg("El servidor de PLOMO devolvió datos no válidos."))?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> AppResult<()> {
        let has_loader = self
            .forge
            .as_deref()
            .is_some_and(|v| !v.trim().is_empty())
            || self
                .neoforge
                .as_deref()
                .is_some_and(|v| !v.trim().is_empty());

        let has_components = self
            .mmc_pack
            .get("components")
            .and_then(|v| v.as_array())
            .is_some_and(|a| !a.is_empty());

        if self.schema != 1
            || self.pack != "PLOMO"
            || self.version.trim().is_empty()
            || self.minecraft.trim().is_empty()
            || !has_loader
            || self.java < 8
            || !has_components
        {
            return Err(AppError::msg(
                "La versión publicada de PLOMO no es compatible con este launcher.",
            ));
        }

        let parsed_base = Url::parse(&self.base_url).map_err(|_| {
            AppError::msg("La dirección de descarga de PLOMO no es válida.")
        })?;
        if !self.base_url.ends_with('/')
            || (parsed_base.scheme() != "https" && parsed_base.scheme() != "http")
        {
            return Err(AppError::msg(
                "La dirección de descarga de PLOMO no es válida.",
            ));
        }

        let mut seen = HashSet::with_capacity(self.files.len());
        for entry in &self.files {
            if !validate_path(&entry.path) || !is_valid_sha256(&entry.sha256) {
                return Err(AppError::msg(
                    "El servidor de PLOMO publicó un archivo con datos no válidos.",
                ));
            }
            let folded = entry.path.to_lowercase();
            if !seen.insert(folded) {
                return Err(AppError::msg(
                    "El servidor de PLOMO publicó rutas duplicadas en el manifiesto.",
                ));
            }
        }
        Ok(())
    }

    pub fn loader_summary(&self) -> String {
        if let Some(nf) = self.neoforge.as_deref().filter(|s| !s.is_empty()) {
            format!("NeoForge {nf}")
        } else if let Some(fg) = self.forge.as_deref().filter(|s| !s.is_empty()) {
            format!("Forge {fg}")
        } else {
            String::new()
        }
    }
}

pub fn validate_path(path: &str) -> bool {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') || path.contains(':') {
        return false;
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() < 2 {
        return false;
    }
    if parts.iter().any(|p| p.is_empty() || *p == "." || *p == "..") {
        return false;
    }
    let top = parts[0].to_lowercase();
    !PRESERVED_TOP_DIRS.contains(&top.as_str())
}

pub fn is_valid_sha256(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn file_sha256(path: &Path) -> AppResult<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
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

pub fn destination_path(minecraft_dir: &Path, rel: &str) -> PathBuf {
    let mut out = minecraft_dir.to_path_buf();
    for segment in rel.split('/') {
        out.push(segment);
    }
    out
}

pub fn is_instance_installed(paths: &DataPaths) -> bool {
    paths.instance_dir().join("mmc-pack.json").is_file()
        && paths.plomo_state_dir().join("installed-manifest.json").is_file()
}

pub fn read_installed_manifest(paths: &DataPaths) -> Option<InstalledInfo> {
    let path = paths.plomo_state_dir().join("installed-manifest.json");
    let bytes = std::fs::read(path).ok()?;
    let val: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let version = val.get("version")?.as_str()?.to_string();
    let channel = val
        .get("channel")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    let files: Vec<ManifestFile> = val
        .get("files")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    Some(InstalledInfo {
        version,
        channel,
        files,
    })
}

pub async fn fetch_manifest(paths: &DataPaths, alpha: bool) -> AppResult<(Manifest, Vec<u8>)> {
    let url = if alpha {
        ALPHA_MANIFEST_URL
    } else {
        RELEASE_MANIFEST_URL
    };
    let suffix = if alpha { "-alpha" } else { "" };
    let state_dir = paths.plomo_state_dir();
    let cache_body_path = state_dir.join(format!("manifest-cache{suffix}.json"));
    let cache_etag_path = state_dir.join(format!("manifest-cache{suffix}.etag"));

    let cached_body = std::fs::read(&cache_body_path).ok();
    let cached_etag = std::fs::read_to_string(&cache_etag_path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent("PLOMO-Launcher/2")
        .build()
        .map_err(|e| AppError::msg(format!("No se pudo inicializar HTTP: {e}")))?;

    let mut req = client.get(url);
    if cached_body.is_some() {
        if let Some(etag) = &cached_etag {
            req = req.header(IF_NONE_MATCH, etag);
        }
    }

    let response = req
        .send()
        .await
        .map_err(|e| AppError::msg(format!("No se pudo conectar con el servidor de PLOMO: {e}")))?;

    let status = response.status();
    if status == StatusCode::NOT_MODIFIED {
        if let Some(body) = cached_body {
            let manifest = Manifest::parse_and_validate(&body)?;
            return Ok((manifest, body));
        }
    }

    if !status.is_success() {
        return Err(AppError::msg(format!(
            "No se pudo obtener el manifiesto ({url}): HTTP {}",
            status.as_u16()
        )));
    }

    let etag = response
        .headers()
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .map(ToString::to_string);

    let bytes = response
        .bytes()
        .await
        .map_err(|e| AppError::msg(format!("Error leyendo el manifiesto: {e}")))?
        .to_vec();

    let manifest = Manifest::parse_and_validate(&bytes)?;

    if let Some(tag) = etag {
        let _ = write_atomic(&cache_body_path, &bytes);
        let _ = write_atomic(&cache_etag_path, tag.as_bytes());
    }

    Ok((manifest, bytes))
}

/// Fast startup plan (matching v1):
/// - Missing local file -> download
/// - Hash changed relative to `.plomo/installed-manifest.json` -> download
/// - No prior installed manifest -> check size + SHA-256 on disk
/// - Otherwise -> keep untouched even if modified by the player/game (use Verify to repair)
pub fn plan_update(manifest: &Manifest, paths: &DataPaths) -> UpdatePlan {
    let installed = is_instance_installed(paths);
    let installed_info = read_installed_manifest(paths);

    let mut baseline: HashMap<String, String> = HashMap::new();
    let mut installed_version = String::new();
    let mut installed_channel: Option<String> = None;

    if let Some(info) = installed_info {
        installed_version = info.version;
        installed_channel = info.channel;
        for f in info.files {
            baseline.insert(f.path.to_lowercase(), f.sha256);
        }
    }

    let mc_dir = paths.minecraft_dir();
    let mut pending = Vec::new();
    let mut total_bytes = 0u64;

    for entry in &manifest.files {
        let local = destination_path(&mc_dir, &entry.path);
        let needed = if !local.is_file() {
            true
        } else if !baseline.is_empty() {
            baseline.get(&entry.path.to_lowercase()) != Some(&entry.sha256)
        } else {
            let meta_ok = std::fs::metadata(&local)
                .map(|m| m.len() == entry.size)
                .unwrap_or(false);
            !meta_ok
                || file_sha256(&local)
                    .map(|h| h != entry.sha256)
                    .unwrap_or(true)
        };

        if needed {
            total_bytes += entry.size;
            pending.push(entry.clone());
        }
    }

    let same_channel = installed_channel.as_deref().unwrap_or("")
        == manifest.channel.as_deref().unwrap_or("");
    let is_current = installed && installed_version == manifest.version && same_channel;

    UpdatePlan {
        pending,
        total_bytes,
        is_installed: installed,
        is_current,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest_json(loader_key: &str, loader_ver: &str, mc: &str, java: u32) -> Vec<u8> {
        let sha = "a".repeat(64);
        serde_json::to_vec(&serde_json::json!({
            "schema": 1,
            "pack": "PLOMO",
            "version": "2.0.0-alpha1",
            "channel": "alpha",
            "minecraft": mc,
            loader_key: loader_ver,
            "java": java,
            "mmc_pack": {
                "formatVersion": 1,
                "components": [
                    {"important": true, "uid": "net.minecraft", "version": mc}
                ]
            },
            "base_url": "https://cdn.playplomo.com/files-alpha/",
            "files": [
                {"path": "mods/plomo.jar", "size": 1234, "sha256": sha}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn validates_forge_and_neoforge_manifests() {
        let forge = sample_manifest_json("forge", "47.4.16", "1.20.1", 17);
        assert!(Manifest::parse_and_validate(&forge).is_ok());

        let neoforge = sample_manifest_json("neoforge", "21.1.268", "1.21.1", 21);
        assert!(Manifest::parse_and_validate(&neoforge).is_ok());
    }

    #[test]
    fn rejects_unsafe_and_preserved_paths() {
        assert!(validate_path("mods/plomo.jar"));
        assert!(validate_path("config/plomo/config.json"));
        assert!(!validate_path(""));
        assert!(!validate_path("options.txt"));
        assert!(!validate_path("saves/world/level.dat"));
        assert!(!validate_path("screenshots/a.png"));
        assert!(!validate_path("../evil.jar"));
        assert!(!validate_path("mods/..\\evil.jar"));
        assert!(!validate_path("/abs/path.jar"));
        assert!(!validate_path("C:/mods/a.jar"));
    }

    #[test]
    fn rejects_duplicate_paths_case_insensitive() {
        let sha = "b".repeat(64);
        let raw = serde_json::to_vec(&serde_json::json!({
            "schema": 1,
            "pack": "PLOMO",
            "version": "2.0.0-alpha1",
            "minecraft": "1.21.1",
            "neoforge": "21.1.268",
            "java": 21,
            "mmc_pack": { "formatVersion": 1, "components": [{"uid": "net.minecraft", "version": "1.21.1"}] },
            "base_url": "https://cdn.playplomo.com/files-alpha/",
            "files": [
                {"path": "mods/Test.jar", "size": 10, "sha256": sha},
                {"path": "mods/test.jar", "size": 10, "sha256": sha}
            ]
        }))
        .unwrap();
        assert!(Manifest::parse_and_validate(&raw).is_err());
    }

    #[test]
    fn fast_plan_skips_unchanged_hash_and_queues_missing_or_updated() {
        let root = std::env::temp_dir().join(format!("plomo-plan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = DataPaths {
            root: root.clone(),
            portable: false,
        };
        paths.ensure().unwrap();

        let hash_a = "a".repeat(64);
        let hash_b1 = "b".repeat(64);
        let hash_b2 = "c".repeat(64);
        let hash_c = "d".repeat(64);

        // Existing files on disk
        let mod_a = destination_path(&paths.minecraft_dir(), "mods/a.jar");
        let mod_b = destination_path(&paths.minecraft_dir(), "mods/b.jar");
        std::fs::create_dir_all(mod_a.parent().unwrap()).unwrap();
        std::fs::write(&mod_a, b"player-tweaked").unwrap();
        std::fs::write(&mod_b, b"old-b").unwrap();

        // Mark instance installed with old manifest
        std::fs::write(paths.instance_dir().join("mmc-pack.json"), b"{}").unwrap();
        write_atomic(
            &paths.plomo_state_dir().join("installed-manifest.json"),
            &serde_json::to_vec(&serde_json::json!({
                "version": "2.0.0-alpha1",
                "channel": "alpha",
                "files": [
                    {"path": "mods/a.jar", "size": 10, "sha256": hash_a},
                    {"path": "mods/b.jar", "size": 10, "sha256": hash_b1}
                ]
            }))
            .unwrap(),
        )
        .unwrap();

        let new_manifest = Manifest {
            schema: 1,
            pack: "PLOMO".into(),
            version: "2.0.0-alpha2".into(),
            channel: Some("alpha".into()),
            minecraft: "1.21.1".into(),
            forge: None,
            neoforge: Some("21.1.268".into()),
            java: 21,
            mmc_pack: serde_json::json!({"formatVersion": 1, "components": [{"uid": "net.minecraft", "version": "1.21.1"}]}),
            base_url: "https://cdn.playplomo.com/files-alpha/".into(),
            files: vec![
                ManifestFile { path: "mods/a.jar".into(), size: 10, sha256: hash_a },
                ManifestFile { path: "mods/b.jar".into(), size: 20, sha256: hash_b2 },
                ManifestFile { path: "mods/c.jar".into(), size: 30, sha256: hash_c },
            ],
        };

        let plan = plan_update(&new_manifest, &paths);
        assert!(plan.is_installed);
        assert!(!plan.is_current);
        let queued: Vec<&str> = plan.pending.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(queued, vec!["mods/b.jar", "mods/c.jar"]);
        assert_eq!(plan.total_bytes, 50);

        let _ = std::fs::remove_dir_all(&root);
    }
}
