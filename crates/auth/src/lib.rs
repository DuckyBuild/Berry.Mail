//! Password verifiers and opaque bearer credentials.
mod password;
pub mod totp;
use argon2::{PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use password::MappedArgon2;
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};

pub fn hash_password(password: &str) -> Option<String> {
    let salt = SaltString::generate(&mut OsRng);
    MappedArgon2
        .hash_password(password.as_bytes(), &salt)
        .ok()
        .map(|h| h.to_string())
}

pub fn verify(password: &str, encoded: &str) -> bool {
    PasswordHash::new(encoded).is_ok_and(|hash| {
        MappedArgon2
            .verify_password(password.as_bytes(), &hash)
            .is_ok()
    })
}

// Deliberately omit Debug and Display on bearer credentials.
pub struct SessionToken(String);

impl SessionToken {
    pub fn generate() -> Self {
        let mut bytes = [0; 32];
        OsRng.fill_bytes(&mut bytes);
        Self(hex::encode(bytes))
    }

    pub fn from_bearer(value: String) -> Self {
        Self(value)
    }
    pub fn bearer(&self) -> &str {
        &self.0
    }
    pub fn digest(&self) -> [u8; 32] {
        Sha256::digest(self.0.as_bytes()).into()
    }
}
