//! Minecraft preparation and launch (phase 2).
//!
//! - `meta`:   reads https://cdn.playplomo.com/meta/v1/ (Minecraft 1.20.1/1.21.1, Forge 47.4.16,
//!   NeoForge 21.1.268, LWJGL3, Java runtimes) and checks SHA-256 against each parent index.
//! - `java`:   downloads Java 17 or Java 21 for windows-x64 / mac-os-arm64 / mac-os-x64 into `runtime/`.
//! - `assets`: downloads Minecraft client JAR, libraries, Forge/NeoForge installer + mavenFiles and assets.
//! - `launch`: builds JVM arguments (ForgeWrapper properties, `-XstartOnFirstThread` on macOS,
//!   deduplicated classpath, memory) and spawns the game logging to `logs/launcher-latest.log`.

pub mod assets;
pub mod java;
pub mod launch;
pub mod meta;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::Serialize;

use crate::error::{AppError, AppResult};
use crate::paths::DataPaths;

use self::assets::ensure_libraries_and_assets;
use self::java::ensure_java;
use self::launch::{build_launch_spec, ensure_log_path_display, spawn_game, LaunchAccount};
use self::meta::resolve_instance_meta;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchProgress {
    pub phase: String,
    pub percent: u8,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchStateEvent {
    pub state: String,
    pub exit_code: Option<i32>,
    pub log_file: Option<String>,
    pub error: Option<String>,
}

pub struct LaunchController {
    active: Arc<AtomicBool>,
}

impl LaunchController {
    pub fn new() -> Self {
        Self {
            active: Arc::new(AtomicBool::new(false)),
        }
    }

    #[allow(dead_code)]
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }

    pub async fn prepare_runtime<P>(paths: &DataPaths, on_progress: P) -> AppResult<(meta::ResolvedMeta, std::path::PathBuf)>
    where
        P: Fn(LaunchProgress) + Send + Sync + 'static,
    {
        let on_progress = Arc::new(on_progress);
        on_progress(LaunchProgress {
            phase: "meta".into(),
            percent: 5,
            detail: "Cargando metadatos de Minecraft...".into(),
        });
        let resolved = resolve_instance_meta(paths).await?;

        // Java step (5% -> 35%)
        let cb_java = Arc::clone(&on_progress);
        let java_exe = ensure_java(paths, resolved.java_major, move |pct, detail| {
            let overall = 5 + ((pct as u16 * 30) / 100) as u8;
            cb_java(LaunchProgress {
                phase: "java".into(),
                percent: overall,
                detail,
            });
        })
        .await?;

        // Libraries (35% -> 65%) and Assets (65% -> 98%)
        let cb_assets = Arc::clone(&on_progress);
        ensure_libraries_and_assets(&resolved, paths, move |phase, pct, detail| {
            let overall = match phase {
                "libraries" => 35 + ((pct as u16 * 30) / 100) as u8,
                _ => 65 + ((pct as u16 * 33) / 100) as u8,
            };
            cb_assets(LaunchProgress {
                phase: phase.into(),
                percent: overall,
                detail,
            });
        })
        .await?;

        on_progress(LaunchProgress {
            phase: "ready".into(),
            percent: 100,
            detail: "Java y Minecraft listos".into(),
        });
        Ok((resolved, java_exe))
    }

    pub async fn prepare_and_launch<P, S>(
        &self,
        paths: DataPaths,
        memory_mb: u32,
        account: LaunchAccount,
        on_progress: P,
        on_state: S,
    ) -> AppResult<String>
    where
        P: Fn(LaunchProgress) + Send + Sync + 'static,
        S: Fn(LaunchStateEvent) + Send + Sync + 'static,
    {
        if self
            .active
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(AppError::msg("Minecraft ya está iniciando o en ejecución."));
        }

        let on_progress = Arc::new(on_progress);
        let on_state = Arc::new(on_state);
        let active_guard = Arc::clone(&self.active);

        let prep_result: AppResult<(std::process::Child, String)> = async {
            let cb = Arc::clone(&on_progress);
            let (resolved, java_exe) = Self::prepare_runtime(&paths, move |p| cb(p)).await?;

            on_progress(LaunchProgress {
                phase: "launch".into(),
                percent: 98,
                detail: "Iniciando Minecraft...".into(),
            });

            let spec = build_launch_spec(&resolved, &paths, java_exe, memory_mb, &account)?;
            let log_display = ensure_log_path_display(&spec.log_file);
            let child = spawn_game(&spec)?;
            Ok((child, log_display))
        }
        .await;

        match prep_result {
            Ok((mut child, log_display)) => {
                on_progress(LaunchProgress {
                    phase: "running".into(),
                    percent: 100,
                    detail: "Minecraft en ejecución".into(),
                });
                on_state(LaunchStateEvent {
                    state: "running".into(),
                    exit_code: None,
                    log_file: Some(log_display.clone()),
                    error: None,
                });

                let log_clone = log_display.clone();
                let on_state_bg = Arc::clone(&on_state);
                tokio::task::spawn_blocking(move || {
                    let status = child.wait();
                    active_guard.store(false, Ordering::SeqCst);
                    match status {
                        Ok(exit) => {
                            let code = exit.code();
                            log::info!("PLOMO game process exited with code {:?}", code);
                            on_state_bg(LaunchStateEvent {
                                state: "exited".into(),
                                exit_code: code,
                                log_file: Some(log_clone),
                                error: if code.unwrap_or(0) != 0 {
                                    Some(format!(
                                        "Minecraft cerró con código {}. Revisa launcher-latest.log.",
                                        code.unwrap_or(-1)
                                    ))
                                } else {
                                    None
                                },
                            });
                        }
                        Err(err) => {
                            on_state_bg(LaunchStateEvent {
                                state: "failed".into(),
                                exit_code: None,
                                log_file: Some(log_clone),
                                error: Some(format!("Error monitoreando Minecraft: {err}")),
                            });
                        }
                    }
                });

                Ok(log_display)
            }
            Err(err) => {
                active_guard.store(false, Ordering::SeqCst);
                on_state(LaunchStateEvent {
                    state: "failed".into(),
                    exit_code: None,
                    log_file: None,
                    error: Some(err.to_string()),
                });
                Err(err)
            }
        }
    }
}
