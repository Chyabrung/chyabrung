//! Signed URLs for local disks.

use crate::driver::FileOptions;
use crate::sigv4::hmac;
use base64::Engine;
use chyabrung_core::{Error, Result};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

/// `APP_KEY`, or a random key per process while developing without one.
fn app_key() -> Result<Vec<u8>> {
    chyabrung_core::config::load_dotenv();
    let raw = match std::env::var("APP_KEY") {
        Ok(v) if !v.trim().is_empty() => v,
        _ if chyabrung_core::config::is_local() => {
            static RANDOM: OnceLock<Vec<u8>> = OnceLock::new();
            let key = RANDOM.get_or_init(|| {
                tracing::warn!("APP_KEY is not set; temporary URLs stop working when the app restarts (run `chy key:generate`)");
                [*uuid::Uuid::new_v4().as_bytes(), *uuid::Uuid::new_v4().as_bytes(), *uuid::Uuid::new_v4().as_bytes()].concat()
            });
            return Ok(key.clone());
        }
        _ => return Err(Error::internal("Temporary URLs need APP_KEY in .env (run `chy key:generate`)")),
    };
    let key = match raw.strip_prefix("base64:") {
        Some(b64) => base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|_| Error::internal("APP_KEY has an invalid base64 value"))?,
        None => raw.into_bytes(),
    };
    if key.len() < 32 {
        return Err(Error::internal("APP_KEY must be at least 32 bytes (run `chy key:generate`)"));
    }
    Ok(key)
}

/// What a signed URL allows.
pub(crate) struct Grant<'a> {
    pub disk: &'a str,
    pub method: &'a str,
    pub path: &'a str,
    pub options: FileOptions,
}

impl Grant<'_> {
    fn signature(&self, expires: i64) -> Result<Vec<u8>> {
        let key = hmac(&app_key()?, b"chyabrung/storage-url");
        // JSON keeps the parts apart, whatever characters they contain.
        let text = serde_json::to_vec(&(
            self.disk,
            self.method,
            self.path,
            expires,
            &self.options.disposition,
            &self.options.content_type,
        ))?;
        Ok(hmac(&key, &text))
    }

    /// The query string that proves the grant until `lifetime` is over.
    pub fn query(&self, lifetime: Duration) -> Result<String> {
        let now = chyabrung_core::clock::now_ms() / 1000;
        let expires = now.saturating_add(i64::try_from(lifetime.as_secs()).unwrap_or(i64::MAX).max(1));
        let mut q = vec![("expires".to_string(), expires.to_string())];
        if let Some(d) = &self.options.disposition {
            q.push(("disposition".into(), d.clone()));
        }
        if let Some(t) = &self.options.content_type {
            q.push(("type".into(), t.clone()));
        }
        q.push(("signature".into(), hex::encode(self.signature(expires)?)));
        Ok(crate::sigv4::encode_query(&q))
    }

    /// Check a query string made by [`query`](Self::query), filling in the
    /// options it carries.
    pub fn verify(&mut self, query: &HashMap<String, String>) -> Result<bool> {
        self.options.disposition = query.get("disposition").cloned();
        self.options.content_type = query.get("type").cloned();
        let (Some(expires), Some(sig)) = (query.get("expires").and_then(|e| e.parse::<i64>().ok()), query.get("signature")) else {
            return Ok(false);
        };
        let given = hex::decode(sig).unwrap_or_default();
        let ours = self.signature(expires)?;
        let same = given.len() == ours.len() && given.iter().zip(&ours).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0;
        Ok(same && chyabrung_core::clock::now_ms() / 1000 < expires)
    }
}
