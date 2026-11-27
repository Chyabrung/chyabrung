//! Argon2id password hashing.
//!
//! ```
//! let hash = chyabrung_auth::password::hash("hunter2").unwrap();
//! assert!(chyabrung_auth::password::verify("hunter2", &hash));
//! assert!(!chyabrung_auth::password::verify("wrong", &hash));
//! ```

use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use chyabrung_core::{Error, Result};

/// Hash a password with Argon2id and a random salt (PHC string format).
pub fn hash(password: &str) -> Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| Error::internal(format!("Password hashing failed: {e}")))
}

/// Verify a password against a stored hash. Returns `false` for malformed hashes.
pub fn verify(password: &str, hash: &str) -> bool {
    match PasswordHash::new(hash) {
        Ok(parsed) => Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok(),
        Err(_) => false,
    }
}

/// Hash on a blocking thread (Argon2 is intentionally slow; avoid stalling the runtime).
pub async fn hash_async(password: String) -> Result<String> {
    tokio::task::spawn_blocking(move || hash(&password))
        .await
        .map_err(|e| Error::internal(format!("Password hashing task failed: {e}")))?
}

/// Verify on a blocking thread.
pub async fn verify_async(password: String, hash: String) -> bool {
    tokio::task::spawn_blocking(move || verify(&password, &hash)).await.unwrap_or(false)
}
