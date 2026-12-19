//! Microsoft and offline accounts (phase 3).
//!
//! - Account metadata (username, UUID, kind, skin URL) lives in `<data_root>/accounts.json`.
//! - Microsoft secrets (`refresh_token`, `mc_access_token`) are stored in the OS keychain
//!   (Windows Credential Manager / macOS Keychain) via `keyring`, never in plain JSON.

pub mod microsoft;
pub mod offline;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::config::write_atomic;
use crate::error::{AppError, AppResult};
use crate::minecraft::launch::LaunchAccount;

use self::microsoft::{
    login_interactive, now_unix_secs, refresh_session, MicrosoftTokens,
};
use self::offline::{offline_uuid, validate_username};

const KEYRING_SERVICE: &str = "com.playplomo.launcher";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccountKind {
    Microsoft,
    Offline,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountRecord {
    pub id: String,
    pub kind: AccountKind,
    pub username: String,
    pub uuid: String,
    #[serde(default)]
    pub skin_url: Option<String>,
    #[serde(default)]
    pub expires_at: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountsSnapshot {
    pub accounts: Vec<AccountRecord>,
    pub active_account_id: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct AccountsFile {
    #[serde(default)]
    accounts: Vec<AccountRecord>,
}

// Store refresh and access tokens as separate UTF-8 secrets so each stays well below
// Windows Credential Manager's 2560-byte per-entry limit.
fn save_tokens(account_id: &str, tokens: &MicrosoftTokens) -> AppResult<()> {
    let refresh_entry = keyring::Entry::new(KEYRING_SERVICE, &format!("{account_id}:refresh"))
        .map_err(|e| AppError::msg(format!("No se pudo acceder al llavero del sistema: {e}")))?;
    refresh_entry
        .set_secret(tokens.refresh_token.as_bytes())
        .map_err(|e| AppError::msg(format!("No se pudo guardar refresh_token en el llavero: {e}")))?;

    let access_entry = keyring::Entry::new(KEYRING_SERVICE, &format!("{account_id}:access"))
        .map_err(|e| AppError::msg(format!("No se pudo acceder al llavero del sistema: {e}")))?;
    access_entry
        .set_secret(tokens.mc_access_token.as_bytes())
        .map_err(|e| AppError::msg(format!("No se pudo guardar access_token en el llavero: {e}")))?;
    Ok(())
}

fn load_tokens(account_id: &str) -> AppResult<MicrosoftTokens> {
    let refresh_entry = keyring::Entry::new(KEYRING_SERVICE, &format!("{account_id}:refresh"))
        .map_err(|e| AppError::msg(format!("No se pudo acceder al llavero del sistema: {e}")))?;
    let refresh_bytes = refresh_entry.get_secret().map_err(|_| {
        AppError::msg("No se encontraron credenciales guardadas. Vuelve a iniciar sesión con Microsoft.")
    })?;
    let access_entry = keyring::Entry::new(KEYRING_SERVICE, &format!("{account_id}:access"))
        .map_err(|e| AppError::msg(format!("No se pudo acceder al llavero del sistema: {e}")))?;
    let access_bytes = access_entry.get_secret().map_err(|_| {
        AppError::msg("No se encontraron credenciales guardadas. Vuelve a iniciar sesión con Microsoft.")
    })?;
    Ok(MicrosoftTokens {
        refresh_token: String::from_utf8(refresh_bytes)
            .map_err(|_| AppError::msg("Token guardado corrupto. Vuelve a iniciar sesión."))?,
        mc_access_token: String::from_utf8(access_bytes)
            .map_err(|_| AppError::msg("Token guardado corrupto. Vuelve a iniciar sesión."))?,
    })
}

fn delete_tokens(account_id: &str) {
    for suffix in ["refresh", "access"] {
        if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, &format!("{account_id}:{suffix}")) {
            let _ = entry.delete_credential();
        }
    }
}

pub struct AccountManager {
    file_path: PathBuf,
    accounts: Mutex<Vec<AccountRecord>>,
    login_cancel: Mutex<Option<Arc<AtomicBool>>>,
}

impl AccountManager {
    pub fn load(data_root: &Path) -> Self {
        let file_path = data_root.join("accounts.json");
        let list = match std::fs::read(&file_path) {
            Ok(bytes) => serde_json::from_slice::<AccountsFile>(&bytes)
                .map(|f| f.accounts)
                .unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        Self {
            file_path,
            accounts: Mutex::new(list),
            login_cancel: Mutex::new(None),
        }
    }

    fn persist_list(&self, list: &[AccountRecord]) -> AppResult<()> {
        let payload = AccountsFile {
            accounts: list.to_vec(),
        };
        let bytes = serde_json::to_vec_pretty(&payload)?;
        write_atomic(&self.file_path, &bytes)
    }

    pub async fn snapshot(&self, active_id: Option<String>) -> AccountsSnapshot {
        let list = self.accounts.lock().await;
        let resolved_active = active_id
            .filter(|id| list.iter().any(|a| &a.id == id))
            .or_else(|| list.first().map(|a| a.id.clone()));
        AccountsSnapshot {
            accounts: list.clone(),
            active_account_id: resolved_active,
        }
    }

    pub async fn add_offline(&self, raw_username: &str) -> AppResult<AccountRecord> {
        let username = validate_username(raw_username)?;
        let uuid = offline_uuid(&username);
        let id = format!("offline:{uuid}");
        let record = AccountRecord {
            id: id.clone(),
            kind: AccountKind::Offline,
            username,
            uuid,
            skin_url: None,
            expires_at: None,
        };

        let mut list = self.accounts.lock().await;
        if let Some(existing) = list.iter_mut().find(|a| a.id == id) {
            *existing = record.clone();
        } else {
            list.push(record.clone());
        }
        self.persist_list(&list)?;
        Ok(record)
    }

    pub async fn cancel_microsoft_login(&self) {
        let guard = self.login_cancel.lock().await;
        if let Some(flag) = guard.as_ref() {
            flag.store(true, Ordering::Relaxed);
        }
    }

    pub async fn login_microsoft<F>(&self, open_browser: F) -> AppResult<AccountRecord>
    where
        F: FnOnce(String) -> AppResult<()>,
    {
        let cancel = {
            let mut guard = self.login_cancel.lock().await;
            if let Some(prev) = guard.as_ref() {
                prev.store(true, Ordering::Relaxed);
            }
            let flag = Arc::new(AtomicBool::new(false));
            *guard = Some(Arc::clone(&flag));
            flag
        };

        let res = login_interactive(cancel, open_browser).await;
        *self.login_cancel.lock().await = None;
        let outcome = res?;

        let id = format!("ms:{}", outcome.uuid);
        save_tokens(&id, &outcome.tokens)?;

        let record = AccountRecord {
            id: id.clone(),
            kind: AccountKind::Microsoft,
            username: outcome.username,
            uuid: outcome.uuid,
            skin_url: outcome.skin_url,
            expires_at: Some(outcome.expires_at),
        };

        let mut list = self.accounts.lock().await;
        if let Some(existing) = list.iter_mut().find(|a| a.id == id) {
            *existing = record.clone();
        } else {
            list.push(record.clone());
        }
        self.persist_list(&list)?;
        Ok(record)
    }

    pub async fn remove(&self, account_id: &str) -> AppResult<Option<String>> {
        let mut list = self.accounts.lock().await;
        let removed = list.iter().find(|a| a.id == account_id).cloned();
        list.retain(|a| a.id != account_id);
        self.persist_list(&list)?;
        if let Some(acc) = removed {
            if acc.kind == AccountKind::Microsoft {
                delete_tokens(&acc.id);
            }
        }
        Ok(list.first().map(|a| a.id.clone()))
    }

    /// Resolves the active account into a `LaunchAccount`, silently refreshing Microsoft
    /// tokens when expired (or within 5 minutes of expiry).
    pub async fn resolve_for_launch(&self, active_id: Option<String>) -> AppResult<LaunchAccount> {
        let account = {
            let list = self.accounts.lock().await;
            active_id
                .and_then(|id| list.iter().find(|a| a.id == id).cloned())
                .or_else(|| list.first().cloned())
                .ok_or_else(|| {
                    AppError::msg(
                        "No hay ninguna cuenta configurada. Inicia sesión con Microsoft o agrega un perfil offline.",
                    )
                })?
        };

        match account.kind {
            AccountKind::Offline => Ok(LaunchAccount {
                username: account.username,
                uuid: account.uuid,
                access_token: "0".into(),
                user_type: "legacy".into(),
            }),
            AccountKind::Microsoft => {
                let tokens = load_tokens(&account.id)?;
                let now = now_unix_secs();
                let needs_refresh = account
                    .expires_at
                    .is_none_or(|exp| exp <= now.saturating_add(300));

                if !needs_refresh {
                    return Ok(LaunchAccount {
                        username: account.username,
                        uuid: account.uuid,
                        access_token: tokens.mc_access_token,
                        user_type: "msa".into(),
                    });
                }

                log::info!("Refreshing Microsoft session for {}", account.username);
                let refreshed = refresh_session(&tokens.refresh_token).await?;
                save_tokens(&account.id, &refreshed.tokens)?;

                let mut list = self.accounts.lock().await;
                if let Some(existing) = list.iter_mut().find(|a| a.id == account.id) {
                    existing.username = refreshed.username.clone();
                    existing.skin_url = refreshed.skin_url.clone();
                    existing.expires_at = Some(refreshed.expires_at);
                }
                let _ = self.persist_list(&list);

                Ok(LaunchAccount {
                    username: refreshed.username,
                    uuid: refreshed.uuid,
                    access_token: refreshed.tokens.mc_access_token,
                    user_type: "msa".into(),
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn offline_account_lifecycle_and_launch_resolution() {
        let dir = std::env::temp_dir().join(format!("plomo-acc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mgr = AccountManager::load(&dir);
        let acc = mgr.add_offline("Maxjose").await.unwrap();
        assert_eq!(acc.kind, AccountKind::Offline);
        assert_eq!(acc.username, "Maxjose");

        let snap = mgr.snapshot(Some(acc.id.clone())).await;
        assert_eq!(snap.accounts.len(), 1);
        assert_eq!(snap.active_account_id.as_deref(), Some(acc.id.as_str()));

        let launch = mgr.resolve_for_launch(Some(acc.id.clone())).await.unwrap();
        assert_eq!(launch.username, "Maxjose");
        assert_eq!(launch.user_type, "legacy");
        assert_eq!(launch.access_token, "0");

        let next = mgr.remove(&acc.id).await.unwrap();
        assert!(next.is_none());
        assert!(mgr.resolve_for_launch(None).await.is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
