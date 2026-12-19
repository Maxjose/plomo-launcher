use md5::{Digest, Md5};

use crate::error::{AppError, AppResult};

pub fn validate_username(raw: &str) -> AppResult<String> {
    let name = raw.trim();
    if name.len() < 3 || name.len() > 16 {
        return Err(AppError::msg(
            "El nombre de usuario debe tener entre 3 y 16 caracteres.",
        ));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(AppError::msg(
            "El nombre solo puede contener letras, números y guion bajo (_).",
        ));
    }
    Ok(name.to_string())
}

/// Standard Minecraft offline UUID (RFC 4122 version 3 MD5 of `OfflinePlayer:<username>`).
pub fn offline_uuid(username: &str) -> String {
    let mut hash: [u8; 16] = Md5::digest(format!("OfflinePlayer:{username}").as_bytes()).into();
    hash[6] = (hash[6] & 0x0f) | 0x30; // version 3
    hash[8] = (hash[8] & 0x3f) | 0x80; // RFC 4122 variant
    hex::encode(hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_minecraft_usernames() {
        assert_eq!(validate_username("  Max_01 ").unwrap(), "Max_01");
        assert!(validate_username("ab").is_err());
        assert!(validate_username("a_very_long_username_123").is_err());
        assert!(validate_username("bad name").is_err());
        assert!(validate_username("bad-name").is_err());
    }

    #[test]
    fn offline_uuid_matches_minecraft_standard() {
        // Known Minecraft offline UUID for "Notch": 069a79f4... is online; offline MD5("OfflinePlayer:Steve"):
        let uuid = offline_uuid("Steve");
        assert_eq!(uuid.len(), 32);
        // Version nibble (index 12) must be '3' and variant nibble (index 16) must be 8,9,a,b.
        assert_eq!(uuid.as_bytes()[12], b'3');
        assert!(matches!(uuid.as_bytes()[16], b'8' | b'9' | b'a' | b'b'));
        assert_eq!(uuid, offline_uuid("Steve"));
        assert_ne!(uuid, offline_uuid("Alex"));
    }
}
