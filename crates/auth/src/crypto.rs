//! Keys, HMAC signing and random tokens.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chyabrung_core::duration::Lifetime;
use chyabrung_core::{Error, Result};
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::Sha256;
use std::sync::Arc;

type HmacSha256 = Hmac<Sha256>;

/// Shortest accepted secret key: 32 bytes, the size of the HMAC-SHA256 output.
pub const MIN_KEY_BYTES: usize = 32;

/// A secret key used for signing cookies, sessions and tokens.
#[derive(Clone)]
pub struct Key(Arc<Vec<u8>>);

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(***)")
    }
}

impl Key {
    /// Use raw bytes: at least 32 (`chy key:generate` makes a good one).
    pub fn new(bytes: impl Into<Vec<u8>>) -> Result<Self> {
        let b = bytes.into();
        if b.len() < MIN_KEY_BYTES {
            return Err(Error::internal(format!(
                "Secret key must be at least {MIN_KEY_BYTES} bytes, got {} (run `chy key:generate`)",
                b.len()
            )));
        }
        Ok(Self(Arc::new(b)))
    }

    /// A random 32-byte key (sessions won't survive restarts).
    pub fn generate() -> Self {
        let mut b = vec![0u8; 32];
        rand::thread_rng().fill_bytes(&mut b);
        Self(Arc::new(b))
    }

    /// Read `APP_KEY` (plain text or `base64:...`). In development and testing
    /// a random key is generated with a warning if it is missing; in every
    /// other environment (production, staging...) it is an error.
    pub fn from_env() -> Result<Self> {
        chyabrung_core::config::load_dotenv();
        match std::env::var("APP_KEY") {
            Ok(v) => {
                let bytes = match v.strip_prefix("base64:") {
                    Some(b64) => base64::engine::general_purpose::STANDARD
                        .decode(b64.trim())
                        .map_err(|_| Error::internal("APP_KEY has an invalid base64 value"))?,
                    None => v.into_bytes(),
                };
                Key::new(bytes)
            }
            Err(_) if chyabrung_core::config::is_local() => {
                tracing::warn!("APP_KEY is not set; using a random key (run `chy key:generate`)");
                Ok(Key::generate())
            }
            Err(_) => Err(Error::internal(format!(
                "APP_KEY must be set in {} (run `chy key:generate`)",
                chyabrung_core::config::environment()
            ))),
        }
    }

    /// A separate key for one purpose, derived with HMAC-SHA256.
    ///
    /// Use a different `purpose` for each job (sessions, tokens...) so a value
    /// signed for one can never be accepted by another.
    pub fn derive(&self, purpose: &str) -> Key {
        Key(Arc::new(self.sign_bytes(format!("chyabrung/{purpose}").as_bytes())))
    }

    /// Raw key bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    /// HMAC-SHA256 of `data`.
    pub fn sign_bytes(&self, data: &[u8]) -> Vec<u8> {
        let mut mac = match HmacSha256::new_from_slice(&self.0) {
            Ok(m) => m,
            Err(_) => return Vec::new(),
        };
        mac.update(data);
        mac.finalize().into_bytes().to_vec()
    }

    /// Constant-time check of a signature.
    pub fn verify_bytes(&self, data: &[u8], sig: &[u8]) -> bool {
        match HmacSha256::new_from_slice(&self.0) {
            Ok(mut mac) => {
                mac.update(data);
                mac.verify_slice(sig).is_ok()
            }
            Err(_) => false,
        }
    }

    /// Encrypt a string (XChaCha20-Poly1305). `context` says what it belongs
    /// to, e.g. a user id; [`decrypt`](Self::decrypt) needs the same one, so
    /// a value copied to another row cannot be read there.
    pub fn encrypt(&self, value: &str, context: &str) -> Result<String> {
        let mut out = vec![0u8; 24];
        rand::thread_rng().fill_bytes(&mut out);
        let sealed = self
            .cipher()
            .and_then(|c| c.encrypt(XNonce::from_slice(&out), Payload { msg: value.as_bytes(), aad: context.as_bytes() }).ok())
            .ok_or_else(|| Error::internal("Encryption failed"))?;
        out.extend(sealed);
        Ok(URL_SAFE_NO_PAD.encode(out))
    }

    /// Read a value made by [`encrypt`](Self::encrypt). `None` if it was
    /// changed, or made with another key or context.
    pub fn decrypt(&self, encrypted: &str, context: &str) -> Option<String> {
        let bytes = URL_SAFE_NO_PAD.decode(encrypted).ok()?;
        let (nonce, sealed) = (bytes.get(..24)?, bytes.get(24..)?);
        let plain = self.cipher()?.decrypt(XNonce::from_slice(nonce), Payload { msg: sealed, aad: context.as_bytes() }).ok()?;
        String::from_utf8(plain).ok()
    }

    fn cipher(&self) -> Option<XChaCha20Poly1305> {
        <XChaCha20Poly1305 as chacha20poly1305::KeyInit>::new_from_slice(self.derive("encrypt").bytes()).ok()
    }

    /// Sign a string: returns `value.signature`.
    pub fn sign(&self, value: &str) -> String {
        format!("{value}.{}", URL_SAFE_NO_PAD.encode(self.sign_bytes(value.as_bytes())))
    }

    /// Verify a `value.signature` string and return the value.
    pub fn unsign(&self, signed: &str) -> Option<String> {
        let (value, sig) = signed.rsplit_once('.')?;
        let sig = URL_SAFE_NO_PAD.decode(sig).ok()?;
        self.verify_bytes(value.as_bytes(), &sig).then(|| value.to_string())
    }

    /// A token for a link in an email, such as a password reset. Nothing is
    /// stored: it says until when it is valid, and it only fits `about`.
    ///
    /// ```
    /// # use chyabrung_auth::Key;
    /// # use std::time::Duration;
    /// # let key = Key::generate();
    /// // With the password hash in it, the token stops working once the
    /// // password has changed: it can be used one time.
    /// let token = key.token("password-reset", &["42", "the old password hash"], Duration::from_secs(3600));
    /// assert!(key.token_is_valid("password-reset", &["42", "the old password hash"], &token));
    /// assert!(!key.token_is_valid("password-reset", &["42", "a new password hash"], &token));
    /// ```
    pub fn token(&self, purpose: &str, about: &[&str], valid_for: impl Lifetime) -> String {
        let ends = crate::session::unix_now().saturating_add(valid_for.time_left().as_secs());
        format!("{ends}.{}", URL_SAFE_NO_PAD.encode(self.token_signature(purpose, about, ends)))
    }

    /// Whether [`token`](Self::token) made this token for the same purpose
    /// and the same `about`, and it has not expired.
    pub fn token_is_valid(&self, purpose: &str, about: &[&str], token: &str) -> bool {
        let Some((ends, signature)) = token.split_once('.') else { return false };
        let (Ok(ends), Ok(signature)) = (ends.parse::<u64>(), URL_SAFE_NO_PAD.decode(signature)) else { return false };
        let ours = URL_SAFE_NO_PAD.encode(self.token_signature(purpose, about, ends));
        constant_time_eq(&ours, &URL_SAFE_NO_PAD.encode(signature)) && crate::session::unix_now() < ends
    }

    fn token_signature(&self, purpose: &str, about: &[&str], ends: u64) -> Vec<u8> {
        // JSON keeps the parts apart, whatever they contain.
        self.derive("token").sign_bytes(serde_json::json!([purpose, about, ends]).to_string().as_bytes())
    }
}

/// A random URL-safe token of `bytes` random bytes.
pub fn random_token(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut b);
    URL_SAFE_NO_PAD.encode(b)
}

/// Constant-time string comparison.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_roundtrip() {
        let k = Key::new(b"0123456789abcdef0123456789abcdef".to_vec()).unwrap();
        let s = k.sign("hello");
        assert_eq!(k.unsign(&s).as_deref(), Some("hello"));
        assert!(k.unsign(&s.replace("hello", "hellp")).is_none());
        let other = Key::generate();
        assert!(other.unsign(&s).is_none());
    }

    #[test]
    fn encrypt_roundtrip() {
        let k = Key::generate();
        let e = k.encrypt("secret", "user 1").unwrap();
        assert_ne!(e, k.encrypt("secret", "user 1").unwrap());
        assert_eq!(k.decrypt(&e, "user 1").as_deref(), Some("secret"));
        assert_eq!(k.decrypt(&e, "user 2"), None);
        assert_eq!(Key::generate().decrypt(&e, "user 1"), None);
        assert_eq!(k.decrypt("short", ""), None);
    }

    #[test]
    fn derived_keys_are_independent() {
        let k = Key::new(b"0123456789abcdef0123456789abcdef".to_vec()).unwrap();
        let (a, b) = (k.derive("a"), k.derive("b"));
        assert_eq!(a.bytes().len(), 32);
        assert_eq!(a.bytes(), k.derive("a").bytes());
        assert_ne!(a.bytes(), b.bytes());
        assert!(b.unsign(&a.sign("x")).is_none());
        assert!(k.unsign(&a.sign("x")).is_none());
    }

    #[test]
    fn ct_eq() {
        assert!(constant_time_eq("abc", "abc"));
        assert!(!constant_time_eq("abc", "abd"));
        assert!(!constant_time_eq("abc", "ab"));
        assert_eq!(random_token(32).len(), 43);
    }
}
