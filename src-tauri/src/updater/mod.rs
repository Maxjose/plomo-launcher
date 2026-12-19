//! Modpack updater (phase 1).
//!
//! Reads `manifest.json` / `manifest-alpha.json` from `https://cdn.playplomo.com/`,
//! performs fast incremental diffing against `.plomo/installed-manifest.json`, downloads up to
//! 16 files in parallel over HTTP/1.1 with streaming SHA-256 verification and atomic writes,
//! and supports full integrity verification (`verify`).

pub mod downloader;
pub mod manifest;
pub mod verify;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::Serialize;
use tokio::sync::Mutex;

use crate::error::{AppError, AppResult};
use crate::paths::DataPaths;

use self::downloader::{install_pending, DownloadProgress};
use self::manifest::{
    fetch_manifest, is_instance_installed, plan_update, read_installed_manifest, Manifest,
    ManifestFile,
};
use self::verify::{verify_all, VerifyProgress};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PackState {
    Idle,
    Checking,
    Download,
    Update,
    Ready,
    Installing,
    Verifying,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackSnapshot {
    pub state: PackState,
    pub alpha_channel: bool,
    pub remote_version: Option<String>,
    pub installed_version: Option<String>,
    pub installed_channel: Option<String>,
    pub minecraft: Option<String>,
    pub loader: Option<String>,
    pub java: Option<u32>,
    pub pending_files: usize,
    pub pending_bytes: u64,
    pub total_files: usize,
    pub can_play_offline: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyOutcome {
    pub mismatches: usize,
    pub snapshot: PackSnapshot,
}

struct Inner {
    state: PackState,
    alpha_channel: bool,
    manifest: Option<Manifest>,
    manifest_bytes: Option<Vec<u8>>,
    pending: Vec<ManifestFile>,
    pending_bytes: u64,
    can_play_offline: bool,
    error: Option<String>,
    cancel_flag: Option<Arc<AtomicBool>>,
}

pub struct PackManager {
    inner: Mutex<Inner>,
}

impl PackManager {
    pub fn new(alpha_channel: bool) -> Self {
        Self {
            inner: Mutex::new(Inner {
                state: PackState::Idle,
                alpha_channel,
                manifest: None,
                manifest_bytes: None,
                pending: Vec::new(),
                pending_bytes: 0,
                can_play_offline: false,
                error: None,
                cancel_flag: None,
            }),
        }
    }

    pub async fn snapshot(&self, paths: &DataPaths) -> PackSnapshot {
        let guard = self.inner.lock().await;
        Self::build_snapshot(&guard, paths)
    }

    fn build_snapshot(inner: &Inner, paths: &DataPaths) -> PackSnapshot {
        let installed = read_installed_manifest(paths);
        PackSnapshot {
            state: inner.state,
            alpha_channel: inner.alpha_channel,
            remote_version: inner.manifest.as_ref().map(|m| m.version.clone()),
            installed_version: installed.as_ref().map(|i| i.version.clone()),
            installed_channel: installed.and_then(|i| i.channel),
            minecraft: inner.manifest.as_ref().map(|m| m.minecraft.clone()),
            loader: inner.manifest.as_ref().map(|m| m.loader_summary()),
            java: inner.manifest.as_ref().map(|m| m.java),
            pending_files: inner.pending.len(),
            pending_bytes: inner.pending_bytes,
            total_files: inner.manifest.as_ref().map(|m| m.files.len()).unwrap_or(0),
            can_play_offline: inner.can_play_offline,
            error: inner.error.clone(),
        }
    }

    pub async fn cancel(&self) {
        let guard = self.inner.lock().await;
        if let Some(flag) = &guard.cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
    }

    pub async fn check(&self, paths: &DataPaths, alpha: bool) -> PackSnapshot {
        {
            let mut guard = self.inner.lock().await;
            if matches!(guard.state, PackState::Installing | PackState::Verifying) {
                return Self::build_snapshot(&guard, paths);
            }
            guard.state = PackState::Checking;
            guard.alpha_channel = alpha;
            guard.can_play_offline = false;
            guard.error = None;
        }

        match fetch_manifest(paths, alpha).await {
            Ok((manifest, bytes)) => {
                let plan = plan_update(&manifest, paths);
                let mut guard = self.inner.lock().await;
                guard.pending_bytes = plan.total_bytes;
                guard.pending = plan.pending;
                guard.state = if guard.pending.is_empty() && plan.is_installed && plan.is_current {
                    PackState::Ready
                } else if plan.is_installed {
                    PackState::Update
                } else {
                    PackState::Download
                };
                log::info!(
                    "PLOMO pack check: channel={} version={} pending={} ({} bytes) state={:?}",
                    if alpha { "alpha" } else { "release" },
                    manifest.version,
                    guard.pending.len(),
                    guard.pending_bytes,
                    guard.state
                );
                guard.manifest = Some(manifest);
                guard.manifest_bytes = Some(bytes);
                guard.error = None;
                Self::build_snapshot(&guard, paths)
            }
            Err(err) => {
                let mut guard = self.inner.lock().await;
                guard.state = PackState::Failed;
                guard.can_play_offline = is_instance_installed(paths);
                guard.error = Some(err.to_string());
                log::warn!("PLOMO pack check failed: {err}");
                Self::build_snapshot(&guard, paths)
            }
        }
    }

    pub async fn install<F>(&self, paths: &DataPaths, on_progress: F) -> AppResult<PackSnapshot>
    where
        F: Fn(DownloadProgress) + Send + Sync + 'static,
    {
        let (manifest, manifest_bytes, pending, cancel) = {
            let mut guard = self.inner.lock().await;
            if !matches!(guard.state, PackState::Download | PackState::Update) {
                return Err(AppError::msg("No hay ninguna descarga o actualización pendiente."));
            }
            let manifest = guard
                .manifest
                .clone()
                .ok_or_else(|| AppError::msg("No se ha cargado ningún manifiesto."))?;
            let bytes = guard
                .manifest_bytes
                .clone()
                .ok_or_else(|| AppError::msg("No se ha cargado ningún manifiesto."))?;
            let pending = guard.pending.clone();
            let cancel = Arc::new(AtomicBool::new(false));
            guard.state = PackState::Installing;
            guard.error = None;
            guard.cancel_flag = Some(Arc::clone(&cancel));
            (manifest, bytes, pending, cancel)
        };

        let result =
            install_pending(&manifest, &manifest_bytes, pending, paths, cancel, on_progress).await;

        let mut guard = self.inner.lock().await;
        guard.cancel_flag = None;
        match result {
            Ok(()) => {
                guard.pending.clear();
                guard.pending_bytes = 0;
                guard.state = PackState::Ready;
                guard.error = None;
                Ok(Self::build_snapshot(&guard, paths))
            }
            Err(err) => {
                guard.state = PackState::Failed;
                guard.can_play_offline = false;
                guard.error = Some(err.to_string());
                Err(err)
            }
        }
    }

    pub async fn verify<F>(
        &self,
        paths: &DataPaths,
        alpha: bool,
        on_progress: F,
    ) -> AppResult<VerifyOutcome>
    where
        F: Fn(VerifyProgress) + Send + Sync + 'static,
    {
        // Always refresh the manifest first, matching v1 behavior.
        let check_snap = self.check(paths, alpha).await;
        if check_snap.state == PackState::Failed {
            return Err(AppError::msg(
                check_snap
                    .error
                    .unwrap_or_else(|| "No se pudo consultar el manifiesto.".into()),
            ));
        }

        let (manifest, cancel) = {
            let mut guard = self.inner.lock().await;
            let manifest = guard
                .manifest
                .clone()
                .ok_or_else(|| AppError::msg("No se ha cargado ningún manifiesto."))?;
            let cancel = Arc::new(AtomicBool::new(false));
            guard.state = PackState::Verifying;
            guard.error = None;
            guard.cancel_flag = Some(Arc::clone(&cancel));
            (manifest, cancel)
        };

        let res = verify_all(manifest.clone(), paths.clone(), cancel, on_progress).await;

        let mut guard = self.inner.lock().await;
        guard.cancel_flag = None;
        match res {
            Ok(bad) => {
                let mismatches = bad.len();
                let pending_bytes: u64 = bad.iter().map(|f| f.size).sum();
                let installed = read_installed_manifest(paths);
                let current = installed
                    .as_ref()
                    .is_some_and(|i| i.version == manifest.version);
                guard.pending = bad;
                guard.pending_bytes = pending_bytes;
                guard.state = if mismatches == 0 && current && is_instance_installed(paths) {
                    PackState::Ready
                } else {
                    PackState::Update
                };
                guard.error = None;
                let snapshot = Self::build_snapshot(&guard, paths);
                Ok(VerifyOutcome {
                    mismatches,
                    snapshot,
                })
            }
            Err(err) => {
                guard.state = PackState::Failed;
                guard.error = Some(err.to_string());
                Err(err)
            }
        }
    }
}
