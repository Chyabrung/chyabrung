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

/// A hash of a random password, checked when there is no user, so a missing
/// account takes as long to reject as a wrong password.
fn dummy_hash() -> &'static str {
    static DUMMY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    DUMMY.get_or_init(|| hash(&crate::crypto::random_token(16)).unwrap_or_default())
}

/// Check a login attempt: `hash` is the stored hash, or `None` when no user
/// has that email. Always takes the same time, so attackers cannot tell
/// from the response time which emails have accounts. Use this in login handlers.
///
/// ```
/// let stored = chyabrung_auth::password::hash("hunter2").unwrap();
/// assert!(chyabrung_auth::password::check("hunter2", Some(&stored)));
/// assert!(!chyabrung_auth::password::check("hunter2", None)); // no such user
/// ```
pub fn check(password: &str, hash: Option<&str>) -> bool {
    match hash {
        Some(h) => verify(password, h),
        None => {
            let _ = verify(password, dummy_hash());
            false
        }
    }
}

/// [`check`] on a blocking thread.
pub async fn check_async(password: String, hash: Option<String>) -> bool {
    tokio::task::spawn_blocking(move || check(&password, hash.as_deref())).await.unwrap_or(false)
}
