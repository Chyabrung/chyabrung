use super::{now_ms, CacheStore};
use chyabrung_core::middleware::RateLimitStore;
use chyabrung_core::reexports::futures_util::future::BoxFuture;
use chyabrung_core::{Error, Result};
use std::time::Duration;

#[derive(serde::Serialize, serde::Deserialize)]
struct Window {
    hits: u64,
    resets_at: i64,
}

impl RateLimitStore for CacheStore {
    fn hit(&self, key: String, window: Duration) -> BoxFuture<'static, Result<(u64, Duration)>> {
        let store = self.clone();
        Box::pin(async move {
            let window_ms = window.as_millis().max(1) as i64;
            for _ in 0..20 {
                let now = now_ms();
                let raw = store.driver.get(&key).await?;
                let current = raw.as_deref().and_then(|r| serde_json::from_str::<Window>(r).ok()).filter(|w| w.resets_at > now);
                let next = match current {
                    Some(w) => Window { hits: w.hits + 1, resets_at: w.resets_at },
                    None => Window { hits: 1, resets_at: now + window_ms },
                };
                let left = Duration::from_millis((next.resets_at - now).max(1) as u64);
                if store.driver.compare_and_swap(&key, raw.as_deref(), serde_json::to_string(&next)?, Some(left)).await? {
                    return Ok((next.hits, left));
                }
            }
            Err(Error::unavailable("The rate limit counter is too busy to update"))
        })
    }
}
