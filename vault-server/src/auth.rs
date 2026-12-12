use argon2::password_hash::SaltString;
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use rand::rngs::OsRng;
use rand::RngCore;
use sha2::{Digest, Sha256};

/// Хеширует клиентский `auth_hash` (полученный на клиенте через PBKDF2+HKDF)
/// с помощью Argon2id и криптографически стойкой случайной соли.
pub fn hash_auth_secret(auth_hash: &str) -> Result<String, String> {
    let mut salt_bytes = [0u8; 16];
    OsRng.fill_bytes(&mut salt_bytes);
    let salt = SaltString::encode_b64(&salt_bytes)
        .map_err(|e| format!("Failed to encode salt: {e}"))?;

    let hash = Argon2::default()
        .hash_password(auth_hash.as_bytes(), &salt)
        .map_err(|e| format!("Argon2 hashing failed: {e}"))?;

    Ok(hash.to_string())
}

/// Проверяет клиентский `auth_hash` против сохранённого Argon2id-хеша.
pub fn verify_auth_secret(auth_hash: &str, stored_verifier: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(stored_verifier) else {
        return false;
    };
    Argon2::default()
        .verify_password(auth_hash.as_bytes(), &parsed)
        .is_ok()
}

/// Генерирует 256-битный случайный токен сессии в hex.
pub fn generate_session_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// Хеширует токен сессии через SHA-256 перед сохранением в БД.
pub fn hash_session_token(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

pub fn normalize_email(raw: &str) -> Option<String> {
    let email = raw.trim().to_lowercase();
    if email.len() < 3 || email.len() > 254 || !email.contains('@') {
        return None;
    }
    Some(email)
}
