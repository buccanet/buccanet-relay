//! The relay's private keys at rest: AES-256-GCM under `RELAY_KEYS_SECRET`, a key the database
//! never holds, so a copy of the database alone yields neither private key.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};

const NONCE_BYTES: usize = 12;
/// Binds a sealed blob to its purpose, so it cannot be passed off as another kind of secret.
const LABEL: &[u8] = b"buccanet relay keys v1";

/// The 32 byte key of `RELAY_KEYS_SECRET`, given as unpadded URL safe base64.
#[derive(Clone)]
pub struct KeysSecret([u8; 32]);

impl std::fmt::Debug for KeysSecret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("KeysSecret(..)")
    }
}

impl KeysSecret {
    pub fn from_base64(encoded: &str) -> Option<Self> {
        let bytes = URL_SAFE_NO_PAD.decode(encoded.trim()).ok()?;
        Some(Self(bytes.try_into().ok()?))
    }
}

/// The two private keys, as they are sealed together.
#[derive(Serialize, Deserialize)]
pub struct PrivateKeys {
    #[serde(with = "serde_bytes")]
    pub certificate_private: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub issuer: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
#[error("the relay keys do not open with RELAY_KEYS_SECRET")]
pub struct SealError;

/// A fresh nonce followed by the ciphertext of the keys.
pub fn seal(secret: &KeysSecret, keys: &PrivateKeys) -> Result<Vec<u8>, SealError> {
    let plaintext = serde_json::to_vec(keys).map_err(|_| SealError)?;
    let nonce: [u8; NONCE_BYTES] = rand::random();
    let cipher = Aes256Gcm::new(&secret.0.into());
    let sealed = cipher.encrypt(Nonce::from_slice(&nonce), Payload { msg: &plaintext, aad: LABEL }).map_err(|_| SealError)?;
    Ok([nonce.as_slice(), &sealed].concat())
}

pub fn open(secret: &KeysSecret, sealed: &[u8]) -> Result<PrivateKeys, SealError> {
    if sealed.len() <= NONCE_BYTES {
        return Err(SealError);
    }
    let (nonce, ciphertext) = sealed.split_at(NONCE_BYTES);
    let cipher = Aes256Gcm::new(&secret.0.into());
    let plaintext = cipher.decrypt(Nonce::from_slice(nonce), Payload { msg: ciphertext, aad: LABEL }).map_err(|_| SealError)?;
    serde_json::from_slice(&plaintext).map_err(|_| SealError)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(byte: u8) -> KeysSecret {
        KeysSecret([byte; 32])
    }

    fn keys() -> PrivateKeys {
        PrivateKeys { certificate_private: vec![1; 32], issuer: vec![2; 64] }
    }

    #[test]
    fn sealed_keys_open_with_their_secret_only() {
        let sealed = seal(&secret(7), &keys()).unwrap();
        let opened = open(&secret(7), &sealed).unwrap();
        assert_eq!(opened.certificate_private, vec![1; 32]);
        assert_eq!(opened.issuer, vec![2; 64]);
        assert!(open(&secret(8), &sealed).is_err());
    }

    #[test]
    fn a_changed_byte_is_refused() {
        let mut sealed = seal(&secret(7), &keys()).unwrap();
        let last = sealed.len() - 1;
        sealed[last] ^= 1;
        assert!(open(&secret(7), &sealed).is_err());
        assert!(open(&secret(7), &sealed[..NONCE_BYTES]).is_err());
    }

    #[test]
    fn the_secret_is_32_bytes_of_base64() {
        assert!(KeysSecret::from_base64(&URL_SAFE_NO_PAD.encode([3u8; 32])).is_some());
        assert!(KeysSecret::from_base64(&URL_SAFE_NO_PAD.encode([3u8; 16])).is_none());
        assert!(KeysSecret::from_base64("not base64!").is_none());
    }
}
