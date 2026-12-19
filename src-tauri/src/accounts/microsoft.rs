use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use url::Url;

use crate::error::{AppError, AppResult};

/// Public Microsoft OAuth2 Client ID registered for PLOMO Launcher (same public app as v1).
pub const MS_CLIENT_ID: &str = "04b95d0e-e25e-4a87-8cbe-e4910cb60aa7";
const MS_AUTHORIZE_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize";
const MS_TOKEN_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
const MS_SCOPE: &str = "XboxLive.signin offline_access";
const LOGIN_SUCCESS_PAGE: &str = "https://playplomo.com/login-success/";

const XBL_AUTH_URL: &str = "https://user.auth.xboxlive.com/user/authenticate";
const XSTS_AUTH_URL: &str = "https://xsts.auth.xboxlive.com/xsts/authorize";
const MC_LOGIN_URL: &str = "https://api.minecraftservices.com/authentication/login_with_xbox";
const MC_PROFILE_URL: &str = "https://api.minecraftservices.com/minecraft/profile";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MicrosoftTokens {
    pub refresh_token: String,
    pub mc_access_token: String,
}

#[derive(Debug, Clone)]
pub struct MicrosoftAuthOutcome {
    pub username: String,
    pub uuid: String,
    pub skin_url: Option<String>,
    pub expires_at: u64,
    pub tokens: MicrosoftTokens,
}

#[derive(Debug, Deserialize)]
struct MsTokenResponse {
    access_token: String,
    refresh_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct XblResponse {
    #[serde(rename = "Token")]
    token: String,
    #[serde(rename = "DisplayClaims")]
    display_claims: XblDisplayClaims,
}

#[derive(Debug, Deserialize)]
struct XblDisplayClaims {
    xui: Vec<XblXui>,
}

#[derive(Debug, Deserialize)]
struct XblXui {
    uhs: String,
}

#[derive(Debug, Deserialize)]
struct XstsErrorResponse {
    #[serde(rename = "XErr")]
    xerr: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct McLoginResponse {
    access_token: String,
    expires_in: u64,
}

#[derive(Debug, Deserialize)]
struct McProfileResponse {
    id: String,
    name: String,
    #[serde(default)]
    skins: Vec<McSkin>,
}

#[derive(Debug, Deserialize)]
struct McSkin {
    url: String,
    #[serde(default)]
    state: String,
}

fn random_urlsafe(len_bytes: usize) -> String {
    let mut buf = vec![0u8; len_bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn build_http_client() -> AppResult<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(25))
        .user_agent("PLOMO-Launcher/2")
        .build()
        .map_err(|e| AppError::msg(format!("Error creando cliente HTTP de autenticación: {e}")))
}

/// Runs the interactive Microsoft OAuth2 PKCE flow using a temporary local loopback listener.
pub async fn login_interactive<F>(
    cancel: Arc<AtomicBool>,
    open_browser: F,
) -> AppResult<MicrosoftAuthOutcome>
where
    F: FnOnce(String) -> AppResult<()>,
{
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| AppError::msg(format!("No se pudo abrir el puerto local de inicio de sesión: {e}")))?;
    let port = listener.local_addr()?.port();
    // Azure registration for this Client ID only accepts the http://localhost:<port>/ loopback form.
    let redirect_uri = format!("http://localhost:{port}/");

    let verifier = random_urlsafe(32);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = random_urlsafe(16);

    let mut auth_url = Url::parse(MS_AUTHORIZE_URL)
        .map_err(|e| AppError::msg(format!("URL OAuth inválida: {e}")))?;
    auth_url
        .query_pairs_mut()
        .append_pair("client_id", MS_CLIENT_ID)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", &redirect_uri)
        .append_pair("scope", MS_SCOPE)
        .append_pair("state", &state)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("prompt", "select_account");

    open_browser(auth_url.to_string())?;

    let code = wait_for_oauth_code(&listener, &state, &cancel).await?;

    let client = build_http_client()?;
    let resp = client
        .post(MS_TOKEN_URL)
        .form(&[
            ("client_id", MS_CLIENT_ID),
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", redirect_uri.as_str()),
            ("code_verifier", verifier.as_str()),
            ("scope", MS_SCOPE),
        ])
        .send()
        .await
        .map_err(|e| AppError::msg(format!("No se pudo contactar con Microsoft: {e}")))?;

    if !resp.status().is_success() {
        let status = resp.status().as_u16();
        let body = resp.text().await.unwrap_or_default();
        log::warn!("Microsoft token error HTTP {status}: {body}");
        return Err(AppError::msg(format!(
            "Microsoft rechazó el inicio de sesión (HTTP {status})."
        )));
    }

    let ms_tokens: MsTokenResponse = resp
        .json()
        .await
        .map_err(|e| AppError::msg(format!("Respuesta inesperada de Microsoft: {e}")))?;

    let refresh_token = ms_tokens.refresh_token.ok_or_else(|| {
        AppError::msg("Microsoft no devolvió un token de renovación (refresh_token).")
    })?;

    complete_minecraft_chain(&client, &ms_tokens.access_token, refresh_token).await
}

/// Silently refreshes a Microsoft account using its stored `refresh_token`.
pub async fn refresh_session(refresh_token: &str) -> AppResult<MicrosoftAuthOutcome> {
    let client = build_http_client()?;
    let resp = client
        .post(MS_TOKEN_URL)
        .form(&[
            ("client_id", MS_CLIENT_ID),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("scope", MS_SCOPE),
        ])
        .send()
        .await
        .map_err(|e| AppError::msg(format!("No se pudo renovar la sesión de Microsoft: {e}")))?;

    if !resp.status().is_success() {
        return Err(AppError::msg(
            "Tu sesión de Microsoft caducó. Vuelve a iniciar sesión en Cuentas.",
        ));
    }

    let ms_tokens: MsTokenResponse = resp
        .json()
        .await
        .map_err(|e| AppError::msg(format!("Respuesta inesperada al renovar sesión: {e}")))?;

    let next_refresh = ms_tokens
        .refresh_token
        .unwrap_or_else(|| refresh_token.to_string());

    complete_minecraft_chain(&client, &ms_tokens.access_token, next_refresh).await
}

async fn wait_for_oauth_code(
    listener: &TcpListener,
    expected_state: &str,
    cancel: &AtomicBool,
) -> AppResult<String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(180);

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(AppError::msg("Inicio de sesión cancelado."));
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(AppError::msg(
                "Tiempo agotado esperando la respuesta de Microsoft.",
            ));
        }

        let accept = tokio::time::timeout(Duration::from_millis(250), listener.accept()).await;
        let (mut stream, _) = match accept {
            Ok(Ok(pair)) => pair,
            Ok(Err(e)) => return Err(AppError::Io(e)),
            Err(_) => continue,
        };

        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).await.unwrap_or(0);
        if n == 0 {
            continue;
        }
        let req = String::from_utf8_lossy(&buf[..n]);
        let first_line = req.lines().next().unwrap_or("");
        let target = first_line.split_whitespace().nth(1).unwrap_or("");

        // Ignore favicon or unrelated browser probes; Azure redirects to "/?code=...&state=...".
        if !target.starts_with("/?") && target != "/" {
            let _ = stream
                .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
            continue;
        }

        let parsed = Url::parse(&format!("http://localhost{target}")).ok();
        let mut code = None;
        let mut state = None;
        let mut oauth_error = None;
        if let Some(url) = parsed {
            for (k, v) in url.query_pairs() {
                match k.as_ref() {
                    "code" => code = Some(v.into_owned()),
                    "state" => state = Some(v.into_owned()),
                    "error" => oauth_error = Some(v.into_owned()),
                    _ => {}
                }
            }
        }

        let redirect_response = format!(
            "HTTP/1.1 302 Found\r\nLocation: {LOGIN_SUCCESS_PAGE}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let _ = stream.write_all(redirect_response.as_bytes()).await;
        let _ = stream.shutdown().await;

        if let Some(err) = oauth_error {
            return Err(AppError::msg(format!(
                "Microsoft canceló o rechazó el inicio de sesión ({err})."
            )));
        }
        if state.as_deref() != Some(expected_state) {
            return Err(AppError::msg(
                "El estado de seguridad OAuth no coincide. Vuelve a intentarlo.",
            ));
        }
        if let Some(c) = code {
            return Ok(c);
        }
        return Err(AppError::msg(
            "Microsoft no devolvió el código de autorización.",
        ));
    }
}

async fn complete_minecraft_chain(
    client: &reqwest::Client,
    ms_access_token: &str,
    refresh_token: String,
) -> AppResult<MicrosoftAuthOutcome> {
    // 1. Xbox Live
    let xbl_resp = client
        .post(XBL_AUTH_URL)
        .json(&serde_json::json!({
            "Properties": {
                "AuthMethod": "RPS",
                "SiteName": "user.auth.xboxlive.com",
                "RpsTicket": format!("d={ms_access_token}")
            },
            "RelyingParty": "http://auth.xboxlive.com",
            "TokenType": "JWT"
        }))
        .send()
        .await
        .map_err(|e| AppError::msg(format!("Error conectando con Xbox Live: {e}")))?;

    if !xbl_resp.status().is_success() {
        return Err(AppError::msg(format!(
            "Xbox Live rechazó la autenticación (HTTP {}).",
            xbl_resp.status().as_u16()
        )));
    }
    let xbl: XblResponse = xbl_resp
        .json()
        .await
        .map_err(|e| AppError::msg(format!("Respuesta inválida de Xbox Live: {e}")))?;
    let uhs = xbl
        .display_claims
        .xui
        .first()
        .map(|x| x.uhs.clone())
        .ok_or_else(|| AppError::msg("Xbox Live no devolvió el identificador de usuario (uhs)."))?;

    // 2. XSTS
    let xsts_resp = client
        .post(XSTS_AUTH_URL)
        .json(&serde_json::json!({
            "Properties": {
                "SandboxId": "RETAIL",
                "UserTokens": [xbl.token]
            },
            "RelyingParty": "rp://api.minecraftservices.com/",
            "TokenType": "JWT"
        }))
        .send()
        .await
        .map_err(|e| AppError::msg(format!("Error conectando con XSTS: {e}")))?;

    if !xsts_resp.status().is_success() {
        let err_body = xsts_resp.json::<XstsErrorResponse>().await.ok();
        let msg = match err_body.and_then(|e| e.xerr) {
            Some(2148916233) => {
                "Esta cuenta Microsoft no tiene un perfil de Xbox. Crea uno primero en xbox.com."
            }
            Some(2148916235) => "Xbox Live no está disponible en la región de esta cuenta.",
            Some(2148916238) => {
                "Cuenta infantil de Microsoft: necesita ser añadida a un grupo familiar en xbox.com."
            }
            _ => "Error al autorizar la cuenta con Xbox (XSTS).",
        };
        return Err(AppError::msg(msg));
    }
    let xsts: XblResponse = xsts_resp
        .json()
        .await
        .map_err(|e| AppError::msg(format!("Respuesta inválida de XSTS: {e}")))?;

    // 3. Minecraft Services token
    let mc_resp = client
        .post(MC_LOGIN_URL)
        .json(&serde_json::json!({
            "identityToken": format!("XBL3.0 x={uhs};{}", xsts.token)
        }))
        .send()
        .await
        .map_err(|e| AppError::msg(format!("Error conectando con Minecraft Services: {e}")))?;

    if !mc_resp.status().is_success() {
        return Err(AppError::msg(format!(
            "Minecraft Services rechazó el inicio de sesión (HTTP {}).",
            mc_resp.status().as_u16()
        )));
    }
    let mc_login: McLoginResponse = mc_resp
        .json()
        .await
        .map_err(|e| AppError::msg(format!("Respuesta inválida de Minecraft Services: {e}")))?;

    // 4. Minecraft profile (also confirms Java Edition ownership)
    let profile_resp = client
        .get(MC_PROFILE_URL)
        .bearer_auth(&mc_login.access_token)
        .send()
        .await
        .map_err(|e| AppError::msg(format!("Error obteniendo perfil de Minecraft: {e}")))?;

    if profile_resp.status().as_u16() == 404 {
        return Err(AppError::msg(
            "Esta cuenta Microsoft no posee Minecraft: Java Edition.",
        ));
    }
    if !profile_resp.status().is_success() {
        return Err(AppError::msg(format!(
            "No se pudo leer el perfil de Minecraft (HTTP {}).",
            profile_resp.status().as_u16()
        )));
    }

    let profile: McProfileResponse = profile_resp
        .json()
        .await
        .map_err(|e| AppError::msg(format!("Perfil de Minecraft inválido: {e}")))?;

    let skin_url = profile
        .skins
        .iter()
        .find(|s| s.state.eq_ignore_ascii_case("ACTIVE"))
        .or_else(|| profile.skins.first())
        .map(|s| s.url.clone());

    let expires_at = now_unix_secs().saturating_add(mc_login.expires_in);

    Ok(MicrosoftAuthOutcome {
        username: profile.name,
        uuid: profile.id,
        skin_url,
        expires_at,
        tokens: MicrosoftTokens {
            refresh_token,
            mc_access_token: mc_login.access_token,
        },
    })
}
