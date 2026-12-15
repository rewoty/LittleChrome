//! Zero-Knowledge E2E cryptography 100% wire-compatible with `GeckoChromeVault:v1:*`
//! (`vault-server/web/crypto.js`, `extension/lib/crypto.js`, and Android `VaultCrypto.kt`):
//! - PBKDF2-HMAC-SHA256 (310,000 iterations, salt `"GeckoChromeVault:v1:master:{normalized_email}"`)
//! - HKDF-SHA256 -> 256-bit AES-GCM encryption key + Base64 server auth hash
//! - AES-256-GCM with 12-byte random IV and 128-bit authentication tag
//! - Last-Write-Wins vault merge preserving arbitrary item fields + `neverSave` union
//! - Rejection-sampled password generator, password strength evaluator, and UUID v4 generator

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use hkdf::Hkdf;
use hmac::Hmac;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::Sha256;
use std::collections::{HashMap, HashSet};

pub const PBKDF2_ITERATIONS: u32 = 310_000;

const MASTER_SALT_PREFIX: &str = "GeckoChromeVault:v1:master:";
const ENC_HKDF_SALT: &[u8] = b"GeckoChromeVault:v1:enc-salt";
const ENC_HKDF_INFO: &[u8] = b"vault-encryption-key";
const AUTH_HKDF_SALT: &[u8] = b"GeckoChromeVault:v1:auth-salt";
const AUTH_HKDF_INFO: &[u8] = b"server-auth-hash";
const AES_KEY_LEN: usize = 32;
const GCM_IV_LEN: usize = 12;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DerivedKeys {
    pub encryption_key_b64: String,
    pub auth_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EncryptedPayload {
    pub iv: String,
    pub ciphertext: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PasswordStrength {
    pub score: u8,
    pub label: String,
    pub level: String,
}

/// Normalizes a vault account email (`trim().to_lowercase()`).
#[inline]
pub fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

/// Internal/testable key derivation helper with configurable PBKDF2 iteration count.
pub fn derive_keys_with_iterations(
    email: &str,
    master_password: &str,
    iterations: u32,
) -> DerivedKeys {
    let norm_email = normalize_email(email);
    let mut master_salt = String::with_capacity(MASTER_SALT_PREFIX.len() + norm_email.len());
    master_salt.push_str(MASTER_SALT_PREFIX);
    master_salt.push_str(&norm_email);

    let mut master_bits = [0u8; AES_KEY_LEN];
    let _ = pbkdf2::pbkdf2::<Hmac<Sha256>>(
        master_password.as_bytes(),
        master_salt.as_bytes(),
        iterations.max(1),
        &mut master_bits,
    );

    let hk_enc = Hkdf::<Sha256>::new(Some(ENC_HKDF_SALT), &master_bits);
    let mut enc_key = [0u8; AES_KEY_LEN];
    hk_enc
        .expand(ENC_HKDF_INFO, &mut enc_key)
        .expect("32-byte HKDF-SHA256 expansion is always valid");

    let hk_auth = Hkdf::<Sha256>::new(Some(AUTH_HKDF_SALT), &master_bits);
    let mut auth_bytes = [0u8; AES_KEY_LEN];
    hk_auth
        .expand(AUTH_HKDF_INFO, &mut auth_bytes)
        .expect("32-byte HKDF-SHA256 expansion is always valid");

    // Best-effort zeroization of intermediate key material on stack
    master_bits.fill(0);

    let encryption_key_b64 = BASE64_STANDARD.encode(enc_key);
    let auth_hash = BASE64_STANDARD.encode(auth_bytes);
    enc_key.fill(0);
    auth_bytes.fill(0);

    DerivedKeys {
        encryption_key_b64,
        auth_hash,
    }
}

/// Derives the AES-256-GCM encryption key (Base64) and server auth hash (Base64)
/// using `PBKDF2_ITERATIONS` (310,000) + HKDF-SHA256.
pub fn derive_keys(email: &str, master_password: &str) -> DerivedKeys {
    derive_keys_with_iterations(email, master_password, PBKDF2_ITERATIONS)
}

fn decode_aes_key(encryption_key_b64: &str) -> Result<[u8; AES_KEY_LEN], String> {
    let raw = BASE64_STANDARD
        .decode(encryption_key_b64.trim())
        .map_err(|e| format!("Invalid base64 encryption key: {e}"))?;
    if raw.len() != AES_KEY_LEN {
        return Err(format!(
            "Invalid AES-256 key length: expected {AES_KEY_LEN} bytes, got {}",
            raw.len()
        ));
    }
    let mut key = [0u8; AES_KEY_LEN];
    key.copy_from_slice(&raw);
    Ok(key)
}

/// Encrypts `plaintext_json` with AES-256-GCM using a fresh 12-byte cryptographic random IV.
pub fn encrypt_json(encryption_key_b64: &str, plaintext_json: &str) -> Result<EncryptedPayload, String> {
    let mut key_bytes = decode_aes_key(encryption_key_b64)?;
    let cipher = Aes256Gcm::new_from_slice(&key_bytes)
        .map_err(|e| format!("Failed to initialize AES-256-GCM cipher: {e}"))?;
    key_bytes.fill(0);

    let mut iv = [0u8; GCM_IV_LEN];
    OsRng.fill_bytes(&mut iv);
    let nonce = Nonce::from_slice(&iv);

    let ciphertext = cipher
        .encrypt(nonce, plaintext_json.as_bytes())
        .map_err(|_| "AES-256-GCM encryption failed".to_string())?;

    Ok(EncryptedPayload {
        iv: BASE64_STANDARD.encode(iv),
        ciphertext: BASE64_STANDARD.encode(ciphertext),
    })
}

/// Decrypts an AES-256-GCM payload (`iv_b64`, `ciphertext_b64`) back into a UTF-8 JSON string.
pub fn decrypt_json(
    encryption_key_b64: &str,
    iv_b64: &str,
    ciphertext_b64: &str,
) -> Result<String, String> {
    let mut key_bytes = decode_aes_key(encryption_key_b64)?;
    let iv = BASE64_STANDARD
        .decode(iv_b64.trim())
        .map_err(|e| format!("Invalid base64 IV: {e}"))?;
    if iv.len() != GCM_IV_LEN {
        key_bytes.fill(0);
        return Err(format!(
            "Invalid AES-GCM IV length: expected {GCM_IV_LEN} bytes, got {}",
            iv.len()
        ));
    }
    let ciphertext = BASE64_STANDARD
        .decode(ciphertext_b64.trim())
        .map_err(|e| format!("Invalid base64 ciphertext: {e}"))?;

    let cipher = Aes256Gcm::new_from_slice(&key_bytes)
        .map_err(|e| format!("Failed to initialize AES-256-GCM cipher: {e}"))?;
    key_bytes.fill(0);

    let plaintext = cipher
        .decrypt(Nonce::from_slice(&iv), ciphertext.as_ref())
        .map_err(|_| "AES-256-GCM authentication failed (wrong key or corrupted payload)".to_string())?;

    String::from_utf8(plaintext).map_err(|e| format!("Decrypted payload is not valid UTF-8: {e}"))
}

#[inline]
fn extract_updated_at(item: &Value) -> i64 {
    item.get("updatedAt")
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_u64().map(|u| u.min(i64::MAX as u64) as i64))
                .or_else(|| v.as_f64().map(|f| f as i64))
        })
        .unwrap_or(0)
}

/// Merges two vault JSON documents using `updatedAt` Last-Write-Wins (local wins ties `>=`)
/// and union of `neverSave`, while preserving every extra field on each item object cleanly.
pub fn merge_vaults(local_json: &str, remote_json: &str) -> Result<String, String> {
    let local: Value =
        serde_json::from_str(local_json).map_err(|e| format!("Invalid local vault JSON: {e}"))?;
    let remote: Value =
        serde_json::from_str(remote_json).map_err(|e| format!("Invalid remote vault JSON: {e}"))?;

    if !local.is_object() || !remote.is_object() {
        return Err("Vault JSON root must be an object".to_string());
    }

    let mut order: Vec<String> = Vec::new();
    let mut by_id: HashMap<String, Value> = HashMap::new();

    if let Some(remote_items) = remote.get("items").and_then(Value::as_array) {
        for item in remote_items {
            if let Some(id) = item.get("id").and_then(Value::as_str) {
                if !by_id.contains_key(id) {
                    order.push(id.to_string());
                }
                by_id.insert(id.to_string(), item.clone());
            }
        }
    }

    if let Some(local_items) = local.get("items").and_then(Value::as_array) {
        for item in local_items {
            if let Some(id) = item.get("id").and_then(Value::as_str) {
                let local_ts = extract_updated_at(item);
                match by_id.get(id) {
                    Some(prev) => {
                        if local_ts >= extract_updated_at(prev) {
                            by_id.insert(id.to_string(), item.clone());
                        }
                    }
                    None => {
                        order.push(id.to_string());
                        by_id.insert(id.to_string(), item.clone());
                    }
                }
            }
        }
    }

    let merged_items: Vec<Value> = order
        .into_iter()
        .filter_map(|id| by_id.remove(&id))
        .collect();

    let mut seen_never: HashSet<String> = HashSet::new();
    let mut merged_never: Vec<Value> = Vec::new();
    for source in [&remote, &local] {
        if let Some(arr) = source.get("neverSave").and_then(Value::as_array) {
            for entry in arr {
                if let Some(host) = entry.as_str() {
                    if !host.is_empty() && seen_never.insert(host.to_string()) {
                        merged_never.push(Value::String(host.to_string()));
                    }
                }
            }
        }
    }

    let mut root = Map::new();
    root.insert("schema".to_string(), Value::from(1));
    root.insert("items".to_string(), Value::Array(merged_items));
    root.insert("neverSave".to_string(), Value::Array(merged_never));

    serde_json::to_string(&Value::Object(root))
        .map_err(|e| format!("Failed to serialize merged vault JSON: {e}"))
}

#[inline]
fn uniform_index(max: usize) -> usize {
    debug_assert!(max > 0);
    let max_u64 = max as u64;
    let limit = (0x1_0000_0000u64 / max_u64) * max_u64;
    loop {
        let v = OsRng.next_u32() as u64;
        if v < limit {
            return (v % max_u64) as usize;
        }
    }
}

/// Generates a cryptographically strong random password with exact parity to `crypto.js`
/// and `VaultCrypto.kt` (identical disambiguated character sets + rejection-sampled Fisher-Yates).
pub fn generate_password(
    length: usize,
    upper: bool,
    lower: bool,
    digits: bool,
    symbols: bool,
) -> String {
    const UPPER_SET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ";
    const LOWER_SET: &[u8] = b"abcdefghijkmnopqrstuvwxyz";
    const DIGIT_SET: &[u8] = b"23456789";
    const SYMBOL_SET: &[u8] = b"!@#$%^&*()-_=+[]{}?";
    const FALLBACK_SET: &[u8] = b"abcdefghijkmnopqrstuvwxyz23456789";

    let safe_len = if length == 0 { 18 } else { length.clamp(8, 64) };

    let mut sets: Vec<&[u8]> = Vec::with_capacity(4);
    if upper {
        sets.push(UPPER_SET);
    }
    if lower {
        sets.push(LOWER_SET);
    }
    if digits {
        sets.push(DIGIT_SET);
    }
    if symbols {
        sets.push(SYMBOL_SET);
    }
    if sets.is_empty() {
        sets.push(FALLBACK_SET);
    }

    let mut all: Vec<u8> = Vec::with_capacity(96);
    for set in &sets {
        all.extend_from_slice(set);
    }

    let mut result: Vec<u8> = Vec::with_capacity(safe_len);
    for set in &sets {
        result.push(set[uniform_index(set.len())]);
    }
    while result.len() < safe_len {
        result.push(all[uniform_index(all.len())]);
    }

    // Rejection-sampled Fisher-Yates shuffle
    for i in (1..result.len()).rev() {
        let j = uniform_index(i + 1);
        result.swap(i, j);
    }

    String::from_utf8(result).expect("password character sets are pure ASCII")
}

/// Evaluates password strength with exact parity to `vault-server/web/crypto.js`.
pub fn evaluate_strength(password: &str) -> PasswordStrength {
    if password.is_empty() {
        return PasswordStrength {
            score: 0,
            label: "Пустой".to_string(),
            level: "weak".to_string(),
        };
    }

    let char_len = password.chars().count();
    let mut score: u8 = 0;
    if char_len >= 8 {
        score += 1;
    }
    if char_len >= 12 {
        score += 1;
    }
    if char_len >= 16 {
        score += 1;
    }
    if password.chars().any(|c| c.is_lowercase()) && password.chars().any(|c| c.is_uppercase()) {
        score += 1;
    }
    if password.chars().any(|c| c.is_ascii_digit()) {
        score += 1;
    }
    if password.chars().any(|c| !c.is_ascii_alphanumeric()) {
        score += 1;
    }

    let lower = password.to_lowercase();
    if lower.starts_with("123456")
        || lower.starts_with("password")
        || lower.starts_with("qwerty")
        || lower.starts_with("admin")
        || lower.starts_with("111111")
    {
        score = score.min(1);
    }

    if score <= 2 || char_len < 8 {
        PasswordStrength {
            score,
            label: "Слабый".to_string(),
            level: "weak".to_string(),
        }
    } else if score <= 4 {
        PasswordStrength {
            score,
            label: "Средний".to_string(),
            level: "medium".to_string(),
        }
    } else {
        PasswordStrength {
            score,
            label: "Надёжный".to_string(),
            level: "strong".to_string(),
        }
    }
}

/// Generates a random RFC-4122 version 4 UUID string (`xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx`).
pub fn random_uuid_v4() -> String {
    let mut b = [0u8; 16];
    OsRng.fill_bytes(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3],
        b[4], b[5],
        b[6], b[7],
        b[8], b[9],
        b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derive_keys_is_deterministic_case_insensitive_and_distinct() {
        // Fast derivation check for email normalization & password sensitivity
        let f1 = derive_keys_with_iterations("  User@Example.COM ", "SuperSecret123!", 1_000);
        let f2 = derive_keys_with_iterations("user@example.com", "SuperSecret123!", 1_000);
        let f3 = derive_keys_with_iterations("user@example.com", "DifferentPass!", 1_000);
        assert_eq!(f1, f2);
        assert_ne!(f1.auth_hash, f3.auth_hash);
        assert_ne!(f1.encryption_key_b64, f3.encryption_key_b64);
        assert_ne!(f1.encryption_key_b64, f1.auth_hash);

        // Known-answer wire-compatibility vector generated with Node.js WebCrypto (`crypto.js`)
        let kat = derive_keys_with_iterations("alice@littlechrome.app", "MasterPass#2026", 1_000);
        assert_eq!(
            kat.encryption_key_b64,
            "Xo0H7ner/1pMzSxjoCCbUQF2Ol6yUx5lDt8Fz96pHYc="
        );
        assert_eq!(
            kat.auth_hash,
            "380o38bAx5g1ZSer6yB3LHRs2bGU3vD3Bjrc6E0owFQ="
        );

        // Full 310,000-iteration production key derivation + AES-256-GCM roundtrip
        let full = derive_keys("alice@littlechrome.app", "MasterPass#2026");
        let full_repeat = derive_keys(" ALICE@littlechrome.app ", "MasterPass#2026");
        assert_eq!(full, full_repeat);
        assert_eq!(
            BASE64_STANDARD.decode(&full.encryption_key_b64).unwrap().len(),
            32
        );
        assert_eq!(BASE64_STANDARD.decode(&full.auth_hash).unwrap().len(), 32);

        let payload = r#"{"schema":1,"items":[{"id":"1","name":"Spotify"}],"neverSave":[]}"#;
        let enc = encrypt_json(&full.encryption_key_b64, payload).expect("encrypt");
        let dec = decrypt_json(&full.encryption_key_b64, &enc.iv, &enc.ciphertext).expect("decrypt");
        assert_eq!(dec, payload);

        // Wrong key must fail GCM tag verification
        let wrong = derive_keys_with_iterations("alice@littlechrome.app", "WrongPass", 1_000);
        assert!(decrypt_json(&wrong.encryption_key_b64, &enc.iv, &enc.ciphertext).is_err());
    }

    #[test]
    fn merge_vaults_lww_preserves_extra_fields_and_unions_never_save() {
        let local = r#"{
            "schema": 1,
            "items": [
                {"id": "a", "name": "NewLocal", "updatedAt": 200, "customTag": "keep-me", "deleted": false},
                {"id": "c", "name": "LocalOnly", "updatedAt": 120}
            ],
            "neverSave": ["a.com", "shared.com"]
        }"#;
        let remote = r#"{
            "schema": 1,
            "items": [
                {"id": "a", "name": "OldRemote", "updatedAt": 100},
                {"id": "b", "name": "RemoteNewer", "updatedAt": 300, "extraField": 42}
            ],
            "neverSave": ["b.com", "shared.com"]
        }"#;

        let merged_str = merge_vaults(local, remote).expect("merge succeeds");
        let merged: Value = serde_json::from_str(&merged_str).unwrap();
        assert_eq!(merged["schema"], 1);
        let items = merged["items"].as_array().unwrap();
        assert_eq!(items.len(), 3);

        let item_a = items.iter().find(|i| i["id"] == "a").unwrap();
        assert_eq!(item_a["name"], "NewLocal");
        assert_eq!(item_a["customTag"], "keep-me");

        let item_b = items.iter().find(|i| i["id"] == "b").unwrap();
        assert_eq!(item_b["name"], "RemoteNewer");
        assert_eq!(item_b["extraField"], 42);

        let never: Vec<&str> = merged["neverSave"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(never, vec!["b.com", "shared.com", "a.com"]);
    }

    #[test]
    fn generate_password_respects_charsets_and_length() {
        let pwd = generate_password(20, true, true, true, true);
        assert_eq!(pwd.len(), 20);
        assert!(pwd.bytes().any(|b| b"ABCDEFGHJKLMNPQRSTUVWXYZ".contains(&b)));
        assert!(pwd.bytes().any(|b| b"abcdefghijkmnopqrstuvwxyz".contains(&b)));
        assert!(pwd.bytes().any(|b| b"23456789".contains(&b)));
        assert!(pwd.bytes().any(|b| b"!@#$%^&*()-_=+[]{}?".contains(&b)));
        assert_eq!(evaluate_strength(&pwd).level, "strong");

        // Clamping min/max and fallback when all charsets false
        assert_eq!(generate_password(3, false, false, false, false).len(), 8);
        assert_eq!(generate_password(100, true, false, false, false).len(), 64);
    }

    #[test]
    fn evaluate_strength_and_uuid_v4() {
        assert_eq!(evaluate_strength("").label, "Пустой");
        assert_eq!(evaluate_strength("abc").level, "weak");
        assert_eq!(evaluate_strength("Password123!SuperLong").level, "weak");
        assert_eq!(evaluate_strength("qwerty2026!@#").level, "weak");
        assert_eq!(evaluate_strength("Abcdef12").level, "medium");
        assert_eq!(evaluate_strength("X9#kL2!mP8@qR4zW").level, "strong");

        let u1 = random_uuid_v4();
        let u2 = random_uuid_v4();
        assert_eq!(u1.len(), 36);
        assert_eq!(&u1[14..15], "4");
        assert!(matches!(&u1[19..20], "8" | "9" | "a" | "b"));
        assert_ne!(u1, u2);
    }
}
