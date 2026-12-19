use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::paths::DataPaths;

use super::meta::{
    library_applies_to_current_os, library_disk_path, maven_dedup_key, ResolvedMeta,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchAccount {
    pub username: String,
    pub uuid: String,
    pub access_token: String,
    pub user_type: String,
}

impl LaunchAccount {
    /// Deterministic standard offline UUID (UUID v3 of `OfflinePlayer:<username>`).
    /// Used as fallback during Phase 2 until Phase 3 wires full Microsoft/Offline accounts.
    pub fn offline_fallback(username: &str) -> Self {
        let mut bytes = [0u8; 16];
        let input = format!("OfflinePlayer:{username}");
        let digest = sha2::Sha256::digest(input.as_bytes());
        bytes.copy_from_slice(&digest[..16]);
        bytes[6] = (bytes[6] & 0x0f) | 0x30;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let uuid = format!(
            "{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            bytes[0], bytes[1], bytes[2], bytes[3],
            bytes[4], bytes[5], bytes[6], bytes[7],
            bytes[8], bytes[9], bytes[10], bytes[11],
            bytes[12], bytes[13], bytes[14], bytes[15]
        );
        Self {
            username: username.to_string(),
            uuid,
            access_token: "0".to_string(),
            user_type: "legacy".to_string(),
        }
    }
}

use sha2::Digest;

#[derive(Debug, Clone)]
pub struct LaunchSpec {
    pub java_exe: PathBuf,
    pub working_dir: PathBuf,
    pub args: Vec<String>,
    pub log_file: PathBuf,
}

pub fn build_launch_spec(
    meta: &ResolvedMeta,
    paths: &DataPaths,
    java_exe: PathBuf,
    memory_mb: u32,
    account: &LaunchAccount,
) -> AppResult<LaunchSpec> {
    let libs_dir = paths.libraries_dir();
    let mc_dir = paths.minecraft_dir();
    let assets_dir = paths.assets_dir();
    let natives_dir = paths.instance_dir().join("natives");
    std::fs::create_dir_all(&natives_dir)?;

    // Build deduplicated classpath: loader libraries take precedence over LWJGL and vanilla Minecraft.
    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut cp_entries: Vec<PathBuf> = Vec::new();

    let mut add_libs = |libs: &[super::meta::MetaLibrary]| -> AppResult<()> {
        for lib in libs {
            if !library_applies_to_current_os(lib) {
                continue;
            }
            let key = maven_dedup_key(&lib.name);
            if !seen_keys.insert(key) {
                continue;
            }
            let disk = library_disk_path(&libs_dir, lib)?;
            if disk.is_file() {
                cp_entries.push(disk);
            }
        }
        Ok(())
    };

    if let Some(loader) = &meta.loader {
        add_libs(&loader.libraries)?;
    }
    add_libs(&meta.lwjgl.libraries)?;
    add_libs(&meta.minecraft.libraries)?;

    let main_jar_path = meta
        .minecraft
        .main_jar
        .as_ref()
        .map(|j| library_disk_path(&libs_dir, j))
        .transpose()?;

    // ForgeWrapper handles Minecraft client jar via -Dforgewrapper.minecraft; vanilla needs it on classpath.
    let uses_forgewrapper = meta
        .loader
        .as_ref()
        .and_then(|l| l.main_class.as_deref())
        .is_some_and(|mc| mc.contains("forgewrapper"));

    if !uses_forgewrapper {
        if let Some(jar) = &main_jar_path {
            cp_entries.push(jar.clone());
        }
    }

    let cp_sep = if cfg!(target_os = "windows") { ";" } else { ":" };
    let classpath = cp_entries
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(cp_sep);

    let mut args: Vec<String> = Vec::new();

    // Required on macOS for GLFW / LWJGL window initialization.
    #[cfg(target_os = "macos")]
    args.push("-XstartOnFirstThread".into());

    args.push("-Xms512M".into());
    args.push(format!("-Xmx{memory_mb}M"));

    // JVM args declared by Minecraft and loader metadata.
    let mut seen_jvm: HashSet<String> = HashSet::new();
    for a in meta
        .minecraft
        .jvm_args
        .iter()
        .chain(meta.loader.iter().flat_map(|l| l.jvm_args.iter()))
    {
        if seen_jvm.insert(a.clone()) {
            args.push(a.clone());
        }
    }

    args.push(format!("-Djava.library.path={}", natives_dir.display()));

    if uses_forgewrapper {
        let installer_jar = meta
            .loader
            .as_ref()
            .and_then(|l| {
                l.maven_files
                    .iter()
                    .find(|m| m.name.ends_with(":installer"))
            })
            .map(|m| library_disk_path(&libs_dir, m))
            .transpose()?
            .ok_or_else(|| {
                AppError::msg("No se encontró el instalador de Forge/NeoForge en los metadatos.")
            })?;

        let mc_jar = main_jar_path.ok_or_else(|| {
            AppError::msg("No se encontró el JAR principal de Minecraft en los metadatos.")
        })?;

        args.push(format!("-Dforgewrapper.librariesDir={}", libs_dir.display()));
        args.push(format!("-Dforgewrapper.installer={}", installer_jar.display()));
        args.push(format!("-Dforgewrapper.minecraft={}", mc_jar.display()));
    }

    args.push("-cp".into());
    args.push(classpath);

    let main_class = meta
        .loader
        .as_ref()
        .and_then(|l| l.main_class.clone())
        .or_else(|| meta.minecraft.main_class.clone())
        .ok_or_else(|| AppError::msg("No se encontró la clase principal (mainClass) de Minecraft."))?;
    args.push(main_class);

    let raw_game_args = meta
        .loader
        .as_ref()
        .and_then(|l| l.minecraft_arguments.as_deref())
        .or(meta.minecraft.minecraft_arguments.as_deref())
        .unwrap_or(
            "--username ${auth_player_name} --version ${version_name} --gameDir ${game_directory} --assetsDir ${assets_root} --assetIndex ${assets_index_name} --uuid ${auth_uuid} --accessToken ${auth_access_token} --userType ${user_type} --versionType ${version_type}",
        );

    let asset_index_id = meta
        .minecraft
        .asset_index
        .as_ref()
        .map(|a| a.id.as_str())
        .unwrap_or("legacy");

    let mut vars: HashMap<&str, String> = HashMap::new();
    vars.insert("${auth_player_name}", account.username.clone());
    vars.insert("${version_name}", meta.minecraft.version.clone());
    vars.insert("${game_directory}", mc_dir.display().to_string());
    vars.insert("${assets_root}", assets_dir.display().to_string());
    vars.insert("${assets_index_name}", asset_index_id.to_string());
    vars.insert("${auth_uuid}", account.uuid.clone());
    vars.insert("${auth_access_token}", account.access_token.clone());
    vars.insert("${user_type}", account.user_type.clone());
    vars.insert("${version_type}", "release".to_string());

    for token in raw_game_args.split_whitespace() {
        let mut resolved = token.to_string();
        for (k, v) in &vars {
            if resolved.contains(k) {
                resolved = resolved.replace(k, v);
            }
        }
        args.push(resolved);
    }

    let log_dir = mc_dir.join("logs");
    std::fs::create_dir_all(&log_dir)?;
    let log_file = log_dir.join("launcher-latest.log");

    Ok(LaunchSpec {
        java_exe,
        working_dir: mc_dir,
        args,
        log_file,
    })
}

pub fn spawn_game(spec: &LaunchSpec) -> AppResult<std::process::Child> {
    let stdout_file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&spec.log_file)?;
    let stderr_file = stdout_file.try_clone()?;

    let mut cmd = Command::new(&spec.java_exe);
    cmd.current_dir(&spec.working_dir)
        .args(&spec.args)
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file));

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    log::info!(
        "Launching PLOMO: {} ({} args) log={}",
        spec.java_exe.display(),
        spec.args.len(),
        spec.log_file.display()
    );

    cmd.spawn()
        .map_err(|e| AppError::msg(format!("No se pudo iniciar Minecraft: {e}")))
}

pub fn ensure_log_path_display(path: &Path) -> String {
    path.display().to_string()
}
