use anyhow::{Result, anyhow, bail};
use chrono::Utc;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};

pub const ED25519_PUBLIC_KEY_LENGTH: usize = 32;
pub const ED25519_SIGNATURE_LENGTH: usize = 64;
pub const MAX_MESSAGE_LENGTH: usize = 1024 * 1024;
pub const MIN_TIMESTAMP_TOLERANCE: u64 = 300;
pub const MAX_TIMESTAMP_TOLERANCE: u64 = 3600;

pub fn sign_message(signing_key: &SigningKey, message: &[u8]) -> String {
    let signature: Signature = signing_key.sign(message);
    hex::encode(signature.to_bytes())
}

pub fn verify_signature(public_key_hex: &str, message: &[u8], signature_hex: &str) -> Result<bool> {
    if message.len() > MAX_MESSAGE_LENGTH {
        bail!("message exceeds maximum size limit");
    }

    let public_key_bytes = secure_hex_decode(public_key_hex)?;
    let signature_bytes = secure_hex_decode(signature_hex)?;
    verify_signature_bytes(&public_key_bytes, message, &signature_bytes)
}

pub fn verify_signature_bytes(
    public_key_bytes: &[u8],
    message: &[u8],
    signature_bytes: &[u8],
) -> Result<bool> {
    if public_key_bytes.len() != ED25519_PUBLIC_KEY_LENGTH {
        bail!("invalid public key length");
    }
    if signature_bytes.len() != ED25519_SIGNATURE_LENGTH {
        bail!("invalid signature length");
    }

    let pub_key_array: [u8; 32] = public_key_bytes
        .try_into()
        .map_err(|_| anyhow!("invalid public key bytes"))?;
    let sig_array: [u8; 64] = signature_bytes
        .try_into()
        .map_err(|_| anyhow!("invalid signature bytes"))?;

    let verifying_key =
        VerifyingKey::from_bytes(&pub_key_array).map_err(|e| anyhow!("invalid public key: {e}"))?;
    let signature = Signature::from_bytes(&sig_array);

    Ok(verifying_key.verify(message, &signature).is_ok())
}

pub fn secure_hex_decode(hex_str: &str) -> Result<Vec<u8>> {
    if !hex_str.len().is_multiple_of(2) {
        bail!("malformed hex encoding");
    }
    hex::decode(hex_str).map_err(|_| anyhow!("malformed hex encoding"))
}

pub fn validate_timestamp(timestamp: i64, tolerance_seconds: Option<u64>) -> Result<()> {
    let now = Utc::now().timestamp();
    let tolerance = tolerance_seconds
        .unwrap_or(MIN_TIMESTAMP_TOLERANCE)
        .min(MAX_TIMESTAMP_TOLERANCE) as i64;

    if timestamp < now - tolerance {
        bail!("timestamp too old");
    }
    if timestamp > now + tolerance {
        bail!("timestamp too far in future");
    }
    Ok(())
}

pub fn generate_db_name(name: &str, public_key_hex: &str) -> String {
    format!("{name}-{public_key_hex}")
}

pub fn verify_db_name_secure(db_name: &str, public_key_hex: &str) -> Result<()> {
    let parts: Vec<&str> = db_name.rsplitn(2, '-').collect();
    if parts.len() != 2 {
        bail!("invalid database name format: expected <name>-<public_key>");
    }

    let extracted_pub_key = parts[0];
    let name_part = parts[1];

    if name_part.is_empty() || name_part.len() > 64 {
        bail!("database name prefix invalid");
    }

    let expected_bytes = secure_hex_decode(public_key_hex)?;
    let actual_bytes = secure_hex_decode(extracted_pub_key)?;
    if expected_bytes.len() != ED25519_PUBLIC_KEY_LENGTH || actual_bytes.len() != ED25519_PUBLIC_KEY_LENGTH {
        bail!("invalid public key in database name");
    }

    let mut diff = 0u8;
    for (a, b) in expected_bytes.iter().zip(actual_bytes.iter()) {
        diff |= a ^ b;
    }
    if diff != 0 {
        bail!("public key does not match database name");
    }

    Ok(())
}

pub fn extract_name_from_db(db_name: &str) -> Option<String> {
    let parts: Vec<&str> = db_name.rsplitn(2, '-').collect();
    if parts.len() == 2 && !parts[1].is_empty() {
        Some(parts[1].to_owned())
    } else {
        None
    }
}

pub fn generate_keypair() -> (SigningKey, String) {
    let mut secret_bytes = [0u8; 32];
    getrandom::fill(&mut secret_bytes).expect("OS/Web CSPRNG available");
    let signing_key = SigningKey::from_bytes(&secret_bytes);
    let public_key_hex = hex::encode(signing_key.verifying_key().to_bytes());
    (signing_key, public_key_hex)
}

pub fn secret_to_signing_key(secret_bytes: &[u8; 32]) -> SigningKey {
    SigningKey::from_bytes(secret_bytes)
}

pub fn public_key_hex(signing_key: &SigningKey) -> String {
    hex::encode(signing_key.verifying_key().to_bytes())
}

/// Hash a 4-6 digit PIN with a random 16-byte salt ("<salt_hex>:<sha256_hex>").
pub fn hash_pin(pin: &str) -> Result<String> {
    if pin.len() < 4 || pin.len() > 6 || !pin.chars().all(|c| c.is_ascii_digit()) {
        bail!("PIN must be 4 to 6 digits");
    }
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|e| anyhow!("CSPRNG failed: {e}"))?;
    let digest = compute_pin_digest(&salt, pin);
    Ok(format!("{}:{}", hex::encode(salt), hex::encode(digest)))
}

/// Verify a PIN against a stored "<salt_hex>:<sha256_hex>" value using constant-time equality.
pub fn verify_pin(pin: &str, stored_hash: &str) -> bool {
    let Some((salt_hex, expected_hex)) = stored_hash.split_once(':') else {
        return false;
    };
    let Ok(salt) = hex::decode(salt_hex) else {
        return false;
    };
    let Ok(expected) = hex::decode(expected_hex) else {
        return false;
    };
    let actual = compute_pin_digest(&salt, pin);
    if actual.len() != expected.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in actual.iter().zip(expected.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

fn compute_pin_digest(salt: &[u8], pin: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"cyberfly-pin-v1:");
    hasher.update(salt);
    hasher.update(b":");
    hasher.update(pin.as_bytes());
    hasher.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_and_verify_roundtrip() {
        let (sk, pk) = generate_keypair();
        let msg = b"cyberfly-db:key:value";
        let sig = sign_message(&sk, msg);
        assert!(verify_signature(&pk, msg, &sig).unwrap());
        assert!(!verify_signature(&pk, b"tampered", &sig).unwrap());
    }

    #[test]
    fn db_name_validation_works() {
        let (_, pk) = generate_keypair();
        let db = generate_db_name("sensor-data", &pk);
        assert!(verify_db_name_secure(&db, &pk).is_ok());
        assert_eq!(extract_name_from_db(&db).as_deref(), Some("sensor-data"));
        assert!(verify_db_name_secure("badformat", &pk).is_err());
    }

    #[test]
    fn pin_hashing_and_verification() {
        let stored = hash_pin("123456").unwrap();
        assert!(verify_pin("123456", &stored));
        assert!(!verify_pin("654321", &stored));
        assert!(hash_pin("12").is_err());
        assert!(hash_pin("abcd").is_err());
    }
}
