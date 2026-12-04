use anyhow::{Result, anyhow, bail};
use bip39::{Language, Mnemonic};
use ed25519_dalek::SigningKey;
use hmac::{Hmac, Mac};
use sha2::Sha512;

use crate::models::WalletInfo;

type HmacSha512 = Hmac<Sha512>;

/// Kadena SLIP-0044 coin type is 626; derivation path matching mobile-node is m/44'/626'/0'.
const KADENA_DERIVATION_INDICES: [u32; 3] = [
    44 | 0x8000_0000,
    626 | 0x8000_0000,
    0 | 0x8000_0000,
];

/// Generate a fresh 12-word BIP39 English mnemonic (128-bit entropy).
pub fn generate_mnemonic() -> Result<String> {
    let mut entropy = [0u8; 16];
    getrandom::fill(&mut entropy).map_err(|e| anyhow!("CSPRNG failed: {e}"))?;
    let mnemonic = Mnemonic::from_entropy_in(Language::English, &entropy)
        .map_err(|e| anyhow!("failed to generate mnemonic: {e}"))?;
    Ok(mnemonic.to_string())
}

/// Normalize whitespace and lowercase a mnemonic phrase.
pub fn normalize_mnemonic(phrase: &str) -> String {
    phrase
        .split_whitespace()
        .map(|w| w.to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Validate a BIP39 English mnemonic phrase.
pub fn validate_mnemonic(phrase: &str) -> bool {
    let normalized = normalize_mnemonic(phrase);
    Mnemonic::parse_in_normalized(Language::English, &normalized).is_ok()
}

/// Derive a Kadena-compatible Ed25519 keypair from a 12-word BIP39 mnemonic via SLIP-0010 m/44'/626'/0'.
pub fn derive_wallet_from_mnemonic(phrase: &str) -> Result<WalletInfo> {
    let normalized = normalize_mnemonic(phrase);
    let mnemonic = Mnemonic::parse_in_normalized(Language::English, &normalized)
        .map_err(|e| anyhow!("invalid mnemonic phrase: {e}"))?;

    let seed = mnemonic.to_seed("");
    let (secret_bytes, _) = slip10_ed25519_derive(&seed, &KADENA_DERIVATION_INDICES)?;
    let signing_key = SigningKey::from_bytes(&secret_bytes);
    let public_key = hex::encode(signing_key.verifying_key().to_bytes());
    let secret_key = hex::encode(secret_bytes);
    let account = format!("k:{public_key}");

    Ok(WalletInfo {
        mnemonic: normalized,
        public_key,
        secret_key,
        account,
    })
}

/// Derive only the public key and account from a mnemonic for preview before saving.
pub fn preview_account(phrase: &str) -> Result<String> {
    Ok(derive_wallet_from_mnemonic(phrase)?.account)
}

/// Derive a Kadena account string from a 32-byte hex secret key (mnemonic left empty).
pub fn wallet_from_secret_hex(secret_hex: &str) -> Result<WalletInfo> {
    let bytes = hex::decode(secret_hex.trim()).map_err(|e| anyhow!("invalid hex secret key: {e}"))?;
    let secret_bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| anyhow!("secret key must be exactly 32 bytes (64 hex chars)"))?;
    let signing_key = SigningKey::from_bytes(&secret_bytes);
    let public_key = hex::encode(signing_key.verifying_key().to_bytes());
    let account = format!("k:{public_key}");

    Ok(WalletInfo {
        mnemonic: String::new(),
        public_key,
        secret_key: hex::encode(secret_bytes),
        account,
    })
}

/// Validate a Kadena single-key `k:<64-hex>` account or non-empty named account.
pub fn validate_kadena_account(account: &str) -> Result<()> {
    let trimmed = account.trim();
    if let Some(hex_part) = trimmed.strip_prefix("k:") {
        if hex_part.len() != 64 || !hex_part.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("k: account must have 64 hex characters after k:");
        }
        return Ok(());
    }
    if trimmed.len() < 3 || trimmed.len() > 256 || trimmed.contains('"') || trimmed.contains('\\') {
        bail!("invalid Kadena account format");
    }
    Ok(())
}

/// SLIP-0010 Ed25519 hierarchical key derivation (only hardened children allowed).
fn slip10_ed25519_derive(seed: &[u8], path: &[u32]) -> Result<([u8; 32], [u8; 32])> {
    let mut mac =
        HmacSha512::new_from_slice(b"ed25519 seed").map_err(|_| anyhow!("HMAC init failed"))?;
    mac.update(seed);
    let result = mac.finalize().into_bytes();

    let mut key = [0u8; 32];
    let mut chain_code = [0u8; 32];
    key.copy_from_slice(&result[..32]);
    chain_code.copy_from_slice(&result[32..]);

    for &index in path {
        if index & 0x8000_0000 == 0 {
            bail!("SLIP-0010 Ed25519 requires hardened derivation indices");
        }
        let mut child_mac =
            HmacSha512::new_from_slice(&chain_code).map_err(|_| anyhow!("HMAC init failed"))?;
        child_mac.update(&[0u8]);
        child_mac.update(&key);
        child_mac.update(&index.to_be_bytes());
        let child = child_mac.finalize().into_bytes();
        key.copy_from_slice(&child[..32]);
        chain_code.copy_from_slice(&child[32..]);
    }

    Ok((key, chain_code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generate_and_derive_12_word_wallet() {
        let phrase = generate_mnemonic().unwrap();
        assert_eq!(phrase.split_whitespace().count(), 12);
        assert!(validate_mnemonic(&phrase));

        let w1 = derive_wallet_from_mnemonic(&phrase).unwrap();
        let w2 = derive_wallet_from_mnemonic(&phrase.to_uppercase()).unwrap();
        assert_eq!(w1.public_key.len(), 64);
        assert_eq!(w1.secret_key.len(), 64);
        assert_eq!(w1.account, format!("k:{}", w1.public_key));
        assert_eq!(w1, w2);
    }

    #[test]
    fn slip10_ed25519_matches_reference_vector() {
        // SLIP-0010 Ed25519 Test Vector 1 (seed 000102030405060708090a0b0c0d0e0f -> m/0')
        let seed = hex::decode("000102030405060708090a0b0c0d0e0f").unwrap();
        let (key, chain) = slip10_ed25519_derive(&seed, &[0x8000_0000]).unwrap();
        assert_eq!(
            hex::encode(key),
            "68e0fe46dfb67e368c75379acec591dad19df3cde26e63b93a8e704f1dade7a3"
        );
        assert_eq!(
            hex::encode(chain),
            "8b59aa11380b624e81507a27fedda59fea6d0b779a778918a2fd3590e16e9c69"
        );
    }

    #[test]
    fn known_mnemonic_derivation_is_deterministic() {
        let mnemonic = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        let wallet = derive_wallet_from_mnemonic(mnemonic).unwrap();
        assert!(validate_kadena_account(&wallet.account).is_ok());
        let restored = wallet_from_secret_hex(&wallet.secret_key).unwrap();
        assert_eq!(restored.public_key, wallet.public_key);
        assert_eq!(restored.account, wallet.account);
    }
}
