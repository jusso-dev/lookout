//! Encryption at rest for channel secrets (AES-256-GCM).
//!
//! The key comes from `LOOKOUT_SECRET_KEY` and never touches the database.
//! Stored format: a version byte (`1`), a random 12-byte nonce, then the
//! ciphertext with its 16-byte tag. Callers bind the row id as associated
//! data, so a ciphertext copied onto another row does not decrypt.

use std::fmt;

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::config::Secret;

const VERSION: u8 = 1;
pub const KEY_LEN: usize = 32;

/// A 256-bit key. Never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretKey([u8; KEY_LEN]);

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

impl SecretKey {
    pub fn from_base64(value: &str) -> Result<Self, String> {
        let bytes = STANDARD
            .decode(value.trim())
            .ok()
            .and_then(|b| <[u8; KEY_LEN]>::try_from(b).ok())
            .ok_or(
                "must be 32 random bytes in base64 (generate one with `openssl rand -base64 32`)",
            )?;
        Ok(Self(bytes))
    }

    /// Placeholder keys such as all zeros: every byte the same.
    pub fn is_placeholder(&self) -> bool {
        self.0.iter().all(|b| *b == self.0[0])
    }

    fn cipher(&self) -> LessSafeKey {
        LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &self.0).expect("32-byte AES key"))
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("secret could not be decrypted with LOOKOUT_SECRET_KEY or LOOKOUT_SECRET_KEY_PREVIOUS")]
pub struct DecryptError;

/// The current key, plus the previous one while a rotation is in progress.
#[derive(Debug, Clone)]
pub struct Keyring {
    pub current: SecretKey,
    pub previous: Option<SecretKey>,
}

impl Keyring {
    pub fn new(current: SecretKey) -> Self {
        Self {
            current,
            previous: None,
        }
    }

    /// Encrypt with the current key.
    pub fn seal(&self, secret: &str, aad: &[u8]) -> Vec<u8> {
        let mut nonce = [0u8; NONCE_LEN];
        aws_lc_rs::rand::fill(&mut nonce).expect("system random number generator");
        let mut sealed = secret.as_bytes().to_vec();
        self.current
            .cipher()
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(aad),
                &mut sealed,
            )
            .expect("AES-GCM seal");
        [&[VERSION][..], &nonce, &sealed].concat()
    }

    /// Decrypt with the current key, falling back to the previous one while
    /// a rotation is in progress.
    pub fn open(&self, sealed: &[u8], aad: &[u8]) -> Result<Secret, DecryptError> {
        open_with(&self.current, sealed, aad)
            .or_else(|| {
                self.previous
                    .as_ref()
                    .and_then(|key| open_with(key, sealed, aad))
            })
            .ok_or(DecryptError)
    }
}

fn open_with(key: &SecretKey, sealed: &[u8], aad: &[u8]) -> Option<Secret> {
    let (&version, rest) = sealed.split_first()?;
    if version != VERSION || rest.len() < NONCE_LEN {
        return None;
    }
    let (nonce, ciphertext) = rest.split_at(NONCE_LEN);
    let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
    let mut buffer = ciphertext.to_vec();
    let plain = key
        .cipher()
        .open_in_place(nonce, Aad::from(aad), &mut buffer)
        .ok()?;
    String::from_utf8(plain.to_vec()).ok().map(Secret::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY_A: &str = "CoepXDjsk1Yd5V7jEX6Cn59+MiwYinZMRO3LfuQz4Lc=";
    const KEY_B: &str = "UyoERo6DyV4P2wJ/z+EfJEnLh9PEPYbIHiBOddeXqx8=";

    fn key(s: &str) -> SecretKey {
        SecretKey::from_base64(s).unwrap()
    }

    #[test]
    fn round_trip_with_fresh_nonces() {
        let ring = Keyring::new(key(KEY_A));
        let a = ring.seal("hunter2-signing-secret", b"row-1");
        let b = ring.seal("hunter2-signing-secret", b"row-1");
        assert_ne!(a, b, "nonces must differ");
        assert_eq!(a.len(), 1 + 12 + "hunter2-signing-secret".len() + 16);
        assert!(!a.windows(7).any(|w| w == b"hunter2"));
        let secret = ring.open(&a, b"row-1").unwrap();
        assert_eq!(secret.expose(), "hunter2-signing-secret");
    }

    #[test]
    fn wrong_key_aad_or_tampering_fails() {
        let ring = Keyring::new(key(KEY_A));
        let mut sealed = ring.seal("s3cret", b"row-1");
        assert_eq!(ring.open(&sealed, b"row-2").unwrap_err(), DecryptError);
        assert!(Keyring::new(key(KEY_B)).open(&sealed, b"row-1").is_err());
        let last = sealed.len() - 1;
        sealed[last] ^= 1;
        assert!(ring.open(&sealed, b"row-1").is_err());
        assert!(ring.open(&[], b"row-1").is_err());
        assert!(ring.open(&[2; 40], b"row-1").is_err());
    }

    #[test]
    fn previous_key_decrypts_during_rotation() {
        let old = Keyring::new(key(KEY_A));
        let sealed = old.seal("s3cret", b"row-1");
        let rotated = Keyring {
            current: key(KEY_B),
            previous: Some(key(KEY_A)),
        };
        assert_eq!(rotated.open(&sealed, b"row-1").unwrap().expose(), "s3cret");
        // Re-sealing uses the new key, which the old ring cannot open.
        let resealed = rotated.seal("s3cret", b"row-1");
        assert!(old.open(&resealed, b"row-1").is_err());
    }

    #[test]
    fn key_parsing() {
        assert!(SecretKey::from_base64(KEY_A).is_ok());
        assert!(SecretKey::from_base64("c2hvcnQ=").is_err());
        assert!(SecretKey::from_base64("change-me").is_err());
        let zeros = SecretKey::from_base64(&STANDARD.encode([0u8; 32])).unwrap();
        assert!(zeros.is_placeholder());
        assert!(!key(KEY_A).is_placeholder());
        assert_eq!(format!("{:?}", key(KEY_A)), "[redacted]");
    }
}
