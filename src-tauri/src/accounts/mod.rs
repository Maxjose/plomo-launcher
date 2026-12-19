//! Microsoft and offline accounts (phase 3).
//!
//! - `microsoft`: OAuth2 + PKCE in the system browser (loopback redirect), then Xbox Live -> XSTS ->
//!   Minecraft Services, licence check and profile. Tokens live in the OS keychain
//!   (Windows Credential Manager / macOS Keychain), never in plain JSON.
//! - `offline`:   validated username (3-16 chars, `[A-Za-z0-9_]`) and the standard offline UUID
//!   (name-based UUID v3 of `"OfflinePlayer:<name>"`).
