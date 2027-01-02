//! HS256 JSON Web Tokens.
//!
//! ```
//! use chyabrung_auth::{Jwt, Identity};
//! let jwt = Jwt::new(b"a-very-secret-key-of-32-bytes!!!").unwrap();
//! let token = jwt.issue(&Identity::new("42").with_role("admin")).unwrap();
//! let id: Identity = jwt.verify(&token).unwrap();
//! assert_eq!(id.id, "42");
//! ```

use crate::crypto::Key;
use crate::identity::Identity;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chyabrung_core::{Error, Result};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::time::Duration;

/// JWT issuer / verifier (HS256).
#[derive(Clone, Debug)]
pub struct Jwt {
    key: Key,
    ttl: Duration,
    refresh_ttl: Duration,
    issuer: Option<String>,
    leeway: u64,
}

fn now() -> u64 {
    chyabrung_core::clock::now_ms().unsigned_abs() / 1000
}

impl Jwt {
    /// Create with a secret (at least 32 bytes).
    pub fn new(secret: impl Into<Vec<u8>>) -> Result<Self> {
        Ok(Self::with_key(Key::new(secret)?))
    }

    /// Create from a [`Key`].
    pub fn with_key(key: Key) -> Self {
        Self { key, ttl: Duration::from_secs(3600), refresh_ttl: Duration::from_secs(60 * 60 * 24 * 30), issuer: None, leeway: 30 }
    }

    /// Use `JWT_SECRET`, or a key derived from `APP_KEY`.
    pub fn from_env() -> Result<Self> {
        chyabrung_core::config::load_dotenv();
        match std::env::var("JWT_SECRET") {
            Ok(s) => Self::new(s.into_bytes()),
            // A subkey, so tokens can never be confused with session cookies.
            Err(_) => Ok(Self::with_key(Key::from_env()?.derive("jwt"))),
        }
    }

    /// Token lifetime (default 1 hour).
    pub fn ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl;
        self
    }

    /// How long an app stays logged in without refreshing (default 30 days).
    /// Each refresh starts the time again. For `Tokens`.
    pub fn refresh_ttl(mut self, ttl: Duration) -> Self {
        self.refresh_ttl = ttl;
        self
    }

    #[cfg(feature = "db")]
    pub(crate) fn key(&self) -> &Key {
        &self.key
    }

    #[cfg(feature = "db")]
    pub(crate) fn access_ttl(&self) -> Duration {
        self.ttl
    }

    #[cfg(feature = "db")]
    pub(crate) fn longest_login(&self) -> Duration {
        self.refresh_ttl
    }

    /// Set and require the `iss` claim.
    pub fn issuer(mut self, iss: impl Into<String>) -> Self {
        self.issuer = Some(iss.into());
        self
    }

    /// Issue a token for any serializable claims. `iat`, `exp` (and `iss`) are added.
    pub fn issue<C: Serialize>(&self, claims: &C) -> Result<String> {
        let mut v = serde_json::to_value(claims)?;
        let obj = v.as_object_mut().ok_or_else(|| Error::internal("JWT claims must be a JSON object"))?;
        let iat = now();
        obj.entry("iat").or_insert(iat.into());
        // Every token expires: keep a numeric `exp` from the claims, otherwise use the TTL.
        if !obj.get("exp").is_some_and(|e| e.is_u64()) {
            obj.insert("exp".into(), (iat + self.ttl.as_secs()).into());
        }
        if let Some(iss) = &self.issuer {
            obj.insert("iss".into(), iss.clone().into());
        }
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256","typ":"JWT"}"#);
        let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&v)?);
        let signing_input = format!("{header}.{payload}");
        let sig = URL_SAFE_NO_PAD.encode(self.key.sign_bytes(signing_input.as_bytes()));
        Ok(format!("{signing_input}.{sig}"))
    }

    /// Verify signature, algorithm, expiry (and issuer) and decode the claims.
    /// Tokens must carry a numeric `exp` claim.
    pub fn verify<C: DeserializeOwned>(&self, token: &str) -> Result<C> {
        let invalid = |m: &str| Error::unauthorized(format!("Invalid token: {m}"));
        let mut parts = token.split('.');
        let (Some(h), Some(p), Some(s), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
            return Err(invalid("malformed"));
        };
        let header: serde_json::Value = URL_SAFE_NO_PAD
            .decode(h)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .ok_or_else(|| invalid("bad header"))?;
        if header.get("alg").and_then(|a| a.as_str()) != Some("HS256") {
            return Err(invalid("unsupported algorithm"));
        }
        let sig = URL_SAFE_NO_PAD.decode(s).map_err(|_| invalid("bad signature encoding"))?;
        if !self.key.verify_bytes(format!("{h}.{p}").as_bytes(), &sig) {
            return Err(invalid("signature mismatch"));
        }
        let payload: serde_json::Value = URL_SAFE_NO_PAD
            .decode(p)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .ok_or_else(|| invalid("bad payload"))?;
        let t = now();
        // Tokens without a numeric `exp` would be valid forever, so they are refused.
        let exp = payload.get("exp").and_then(|e| e.as_u64()).ok_or_else(|| invalid("missing exp"))?;
        if t > exp.saturating_add(self.leeway) {
            return Err(Error::unauthorized("Token has expired").with_code("token_expired"));
        }
        if let Some(nbf) = payload.get("nbf").and_then(|e| e.as_u64()) {
            if t + self.leeway < nbf {
                return Err(invalid("not yet valid"));
            }
        }
        if let Some(iss) = &self.issuer {
            if payload.get("iss").and_then(|i| i.as_str()) != Some(iss.as_str()) {
                return Err(invalid("wrong issuer"));
            }
        }
        serde_json::from_value(payload).map_err(|e| invalid(&format!("unexpected claims: {e}")))
    }

    /// Issue a token for an [`Identity`]. In a tenant with its own database, the
    /// token is for that tenant.
    pub fn issue_identity(&self, id: &Identity) -> Result<String> {
        self.issue(&id.clone().placed()?)
    }
}

/// `jwt: Jwt` in a handler: the one registered with `.state(...)`.
impl chyabrung_core::FromRequestParts for Jwt {
    async fn from_request_parts(parts: &mut chyabrung_core::reexports::http::request::Parts) -> chyabrung_core::Result<Self> {
        chyabrung_core::extract::state_from_parts(parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jwt() -> Jwt {
        Jwt::new(b"0123456789abcdef0123456789abcdef".to_vec()).unwrap()
    }

    #[test]
    fn roundtrip_and_tamper() {
        let j = jwt();
        let t = j.issue(&Identity::new("7").with_permission("posts.edit")).unwrap();
        let id: Identity = j.verify(&t).unwrap();
        assert!(id.has_permission("posts.edit"));
        let mut parts: Vec<&str> = t.split('.').collect();
        let forged = URL_SAFE_NO_PAD.encode(br#"{"id":"1","roles":["admin"]}"#);
        parts[1] = &forged;
        assert!(j.verify::<Identity>(&parts.join(".")).is_err());
    }

    #[test]
    fn expiry() {
        let j = jwt();
        let t = j.issue(&serde_json::json!({"id": "1", "exp": 1000})).unwrap();
        let e = j.verify::<Identity>(&t).unwrap_err();
        assert_eq!(e.code(), "token_expired");
    }

    #[test]
    fn tokens_without_expiry_are_refused() {
        let j = jwt();
        // `exp: null` from the caller is replaced, so the issued token still expires.
        let t = j.issue(&serde_json::json!({"id": "1", "exp": null})).unwrap();
        assert!(j.verify::<Identity>(&t).is_ok());
        // A correctly signed token with no `exp` at all is refused.
        let h = URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256","typ":"JWT"}"#);
        let p = URL_SAFE_NO_PAD.encode(br#"{"id":"1"}"#);
        let input = format!("{h}.{p}");
        let sig = URL_SAFE_NO_PAD.encode(j.key.sign_bytes(input.as_bytes()));
        assert!(j.verify::<Identity>(&format!("{input}.{sig}")).is_err());
    }

    #[test]
    fn rejects_alg_none() {
        let j = jwt();
        let h = URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#);
        let p = URL_SAFE_NO_PAD.encode(br#"{"id":"1"}"#);
        assert!(j.verify::<Identity>(&format!("{h}.{p}.")).is_err());
    }

    #[test]
    fn issuer() {
        let a = jwt().issuer("a");
        let b = jwt().issuer("b");
        let t = a.issue(&Identity::new("1")).unwrap();
        assert!(a.verify::<Identity>(&t).is_ok());
        assert!(b.verify::<Identity>(&t).is_err());
    }
}
