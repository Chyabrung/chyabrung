//! Rate limits: how often something may happen.
//!
//! This is the counting. Apps use `chyabrung::rate_limit` and the `Throttle`
//! middleware, which keep the counts in the cache.
//!
//! A client can use its whole allowance at once and then gets it back
//! steadily: with 60 per minute, one more every second. Each key holds one
//! number, the moment its allowance is full again.

use crate::clock;
use crate::error::{Error, Result};
use crate::request::Request;
use futures_util::future::BoxFuture;
use http::{header, HeaderValue};
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// How many times something may happen in a span of time:
/// `Limit::per_minute(5)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit {
    max: u64,
    per: Duration,
}

impl Limit {
    /// `max` times in a span of your own: `Limit::per(100, 5.minutes())`.
    pub fn per(max: u64, span: Duration) -> Self {
        Self { max, per: span.max(Duration::from_millis(1)) }
    }
    /// `max` times per second.
    pub fn per_second(max: u64) -> Self {
        Self::per(max, Duration::from_secs(1))
    }
    /// `max` times per minute.
    pub fn per_minute(max: u64) -> Self {
        Self::per(max, Duration::from_secs(60))
    }
    /// `max` times per hour.
    pub fn per_hour(max: u64) -> Self {
        Self::per(max, Duration::from_secs(3600))
    }
    /// `max` times per day.
    pub fn per_day(max: u64) -> Self {
        Self::per(max, Duration::from_secs(86_400))
    }

    /// How many times.
    pub fn max(&self) -> u64 {
        self.max
    }
    /// In which span of time.
    pub fn span(&self) -> Duration {
        self.per
    }

    /// Microseconds until one attempt has come back.
    fn interval(&self) -> i64 {
        let per = i64::try_from(self.per.as_micros()).unwrap_or(i64::MAX);
        let max = i64::try_from(self.max.max(1)).unwrap_or(i64::MAX);
        (per / max).max(1)
    }

    /// Microseconds until all have come back.
    fn whole(&self) -> i64 {
        self.interval().saturating_mul(i64::try_from(self.max).unwrap_or(i64::MAX))
    }

    /// The moment the allowance is full again after one more attempt at
    /// `now`, or how long to wait for that attempt.
    fn next(&self, full_at: Option<i64>, now: i64) -> std::result::Result<i64, TooManyAttempts> {
        if self.max == 0 {
            return Err(TooManyAttempts { limit: *self, retry_after: self.per });
        }
        // Never more than all of it, also after the limit was made smaller.
        let start = full_at.unwrap_or(now).clamp(now, now.saturating_add(self.whole()));
        let next = start.saturating_add(self.interval());
        match next - now - self.whole() {
            wait if wait > 0 => Err(TooManyAttempts { limit: *self, retry_after: micros(wait) }),
            _ => Ok(next),
        }
    }

    fn quota(&self, full_at: i64, now: i64) -> Quota {
        let remaining = (self.whole() - (full_at - now)).max(0) / self.interval();
        Quota { limit: *self, remaining: u64::try_from(remaining).unwrap_or(0) }
    }
}

fn micros(n: i64) -> Duration {
    Duration::from_micros(u64::try_from(n).unwrap_or(0))
}

/// An attempt that was allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quota {
    limit: Limit,
    remaining: u64,
}

impl Quota {
    /// The limit it was counted against.
    pub fn limit(&self) -> Limit {
        self.limit
    }
    /// How many attempts are left right now.
    pub fn remaining(&self) -> u64 {
        self.remaining
    }
}

/// An attempt that was not allowed. With `?` it becomes a
/// `429 Too Many Requests` response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooManyAttempts {
    limit: Limit,
    retry_after: Duration,
}

impl TooManyAttempts {
    /// The limit that was reached.
    pub fn limit(&self) -> Limit {
        self.limit
    }
    /// How long until the next attempt is allowed.
    pub fn retry_after(&self) -> Duration {
        self.retry_after
    }

    fn seconds(&self) -> u64 {
        self.retry_after.as_millis().div_ceil(1000).max(1) as u64
    }

    pub(crate) fn to_error(self) -> Error {
        Error::too_many_requests(self.to_string())
            .with_details(serde_json::json!({ "retry_after": self.seconds() }))
            .with_header(header::RETRY_AFTER, HeaderValue::from(self.seconds()))
    }
}

impl fmt::Display for TooManyAttempts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (n, unit) = match self.seconds() {
            s if s < 120 => (s, "second"),
            s if s < 7200 => (s.div_ceil(60), "minute"),
            s => (s.div_ceil(3600), "hour"),
        };
        write!(f, "Too many attempts. Please try again in {n} {unit}{}.", if n == 1 { "" } else { "s" })
    }
}

impl std::error::Error for TooManyAttempts {}

/// Where counts are kept. The cache stores implement it, so several servers
/// can count together.
pub trait RateLimitStore: Send + Sync + 'static {
    /// The value of `key`.
    fn read<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<String>>>;
    /// Store `value` for `ttl`, but only if `key` still holds `expected`.
    fn swap<'a>(&'a self, key: &'a str, expected: Option<&'a str>, value: String, ttl: Duration) -> BoxFuture<'a, Result<bool>>;
    /// Remove `key`.
    fn remove<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<()>>;
}

fn now_micros() -> i64 {
    clock::now_ms().saturating_mul(1000)
}

async fn full_at(store: &dyn RateLimitStore, key: &str) -> Result<(Option<String>, Option<i64>)> {
    let raw = store.read(key).await?;
    let at = raw.as_deref().and_then(|v| v.parse().ok());
    Ok((raw, at))
}

/// Count one attempt. `force` counts it also above the limit.
async fn count(store: &dyn RateLimitStore, key: &str, limit: Limit, force: bool) -> Result<std::result::Result<Quota, TooManyAttempts>> {
    for tries in 0..200u64 {
        let (raw, at) = full_at(store, key).await?;
        let now = now_micros();
        let next = match limit.next(at, now) {
            Ok(next) => next,
            Err(_) if force => now.saturating_add(limit.whole()),
            Err(e) => return Ok(Err(e)),
        };
        if store.swap(key, raw.as_deref(), next.to_string(), micros(next - now).max(Duration::from_millis(1))).await? {
            return Ok(Ok(limit.quota(next, now)));
        }
        // Somebody else counted at the same moment.
        if tries > 3 {
            tokio::time::sleep(Duration::from_millis(rand::random::<u64>() % tries.min(20))).await;
        }
    }
    Err(Error::unavailable(format!("The rate limit `{key}` is changed by too many requests at once")))
}

/// Count an attempt if it is within the limit.
pub async fn attempt(store: &dyn RateLimitStore, key: &str, limit: Limit) -> Result<std::result::Result<Quota, TooManyAttempts>> {
    count(store, key, limit, false).await
}

/// Count an attempt, also above the limit.
pub async fn hit(store: &dyn RateLimitStore, key: &str, limit: Limit) -> Result<()> {
    count(store, key, limit, true).await.map(|_| ())
}

/// Whether an attempt would be allowed, without counting it.
pub async fn check(store: &dyn RateLimitStore, key: &str, limit: Limit) -> Result<std::result::Result<Quota, TooManyAttempts>> {
    let (_, at) = full_at(store, key).await?;
    let now = now_micros();
    Ok(limit.next(at, now).map(|_| limit.quota(at.unwrap_or(now).max(now), now)))
}

/// What a visitor who is not logged in is counted by.
#[doc(hidden)]
pub fn visitor_key(req: &Request, trust_proxy: Option<bool>) -> String {
    crate::proxy::visitor_key(req, trust_proxy)
}

// ---- without a cache ---------------------------------------------------------------

/// Upper bound on keys, so rotating addresses cannot exhaust the memory.
const MAX_KEYS: usize = 100_000;

/// Counts in this process, for apps without the cache.
#[derive(Default)]
pub struct MemoryRateLimits {
    keys: Mutex<HashMap<String, (String, i64)>>,
}

impl fmt::Debug for MemoryRateLimits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MemoryRateLimits")
    }
}

impl MemoryRateLimits {
    /// The counts of this process, or of the running test.
    pub fn shared() -> Arc<Self> {
        static SHARED: OnceLock<Arc<MemoryRateLimits>> = OnceLock::new();
        match crate::test_run::TestRun::current() {
            Some(test) => test.get().unwrap_or_else(|| {
                let own = Arc::new(Self::default());
                test.set(own.clone());
                own
            }),
            None => SHARED.get_or_init(Arc::default).clone(),
        }
    }

    fn keys(&self) -> std::sync::MutexGuard<'_, HashMap<String, (String, i64)>> {
        self.keys.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Forget keys that are over, and then those that would be over first: the
/// ones used most keep their count.
fn make_room(keys: &mut HashMap<String, (String, i64)>, now: i64) {
    keys.retain(|_, (_, until)| *until > now);
    if keys.len() >= MAX_KEYS {
        tracing::warn!("rate limits hold {} keys; dropping the least active", keys.len());
        let mut ends: Vec<i64> = keys.values().map(|(_, until)| *until).collect();
        let tenth = ends.len() / 10;
        let (_, end, _) = ends.select_nth_unstable(tenth);
        let (end, mut left) = (*end, tenth + 1);
        keys.retain(|_, (_, until)| {
            let drop = *until <= end && left > 0;
            left -= usize::from(drop);
            !drop
        });
    }
}

impl RateLimitStore for MemoryRateLimits {
    fn read<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<String>>> {
        let now = now_micros();
        let value = self.keys().get(key).filter(|(_, until)| *until > now).map(|(v, _)| v.clone());
        Box::pin(async move { Ok(value) })
    }
    fn swap<'a>(&'a self, key: &'a str, expected: Option<&'a str>, value: String, ttl: Duration) -> BoxFuture<'a, Result<bool>> {
        let now = now_micros();
        let mut keys = self.keys();
        let same = keys.get(key).filter(|(_, until)| *until > now).map(|(v, _)| v.as_str()) == expected;
        if same {
            if keys.len() >= MAX_KEYS && !keys.contains_key(key) {
                make_room(&mut keys, now);
            }
            let ttl = i64::try_from(ttl.as_micros()).unwrap_or(i64::MAX);
            keys.insert(key.to_string(), (value, now.saturating_add(ttl)));
        }
        Box::pin(async move { Ok(same) })
    }
    fn remove<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<()>> {
        self.keys().remove(key);
        Box::pin(async { Ok(()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::{freeze_time, travel};
    use crate::duration::DurationExt;

    #[tokio::test]
    async fn an_allowance_comes_back_steadily() {
        crate::test_run::scope(async {
            freeze_time();
            let s = MemoryRateLimits::default();
            let limit = Limit::per_minute(60);
            for left in (0..60).rev() {
                assert_eq!(attempt(&s, "a", limit).await.unwrap().unwrap().remaining(), left);
            }
            let full = attempt(&s, "a", limit).await.unwrap().unwrap_err();
            assert_eq!((full.retry_after(), full.limit()), (1.seconds(), limit));
            assert!(attempt(&s, "b", limit).await.unwrap().is_ok(), "other keys have their own count");
            travel(1.seconds());
            assert!(attempt(&s, "a", limit).await.unwrap().is_ok());
            assert!(attempt(&s, "a", limit).await.unwrap().is_err());
            travel(10.seconds());
            assert_eq!(check(&s, "a", limit).await.unwrap().unwrap().remaining(), 10);
            travel(1.minutes());
            assert_eq!(check(&s, "a", limit).await.unwrap().unwrap().remaining(), 60);
        })
        .await;
    }

    #[tokio::test]
    async fn check_does_not_count_and_hit_always_does() {
        crate::test_run::scope(async {
            freeze_time();
            let s = MemoryRateLimits::default();
            let limit = Limit::per_hour(2);
            for _ in 0..5 {
                assert_eq!(check(&s, "k", limit).await.unwrap().unwrap().remaining(), 2);
            }
            for _ in 0..5 {
                hit(&s, "k", limit).await.unwrap();
            }
            assert_eq!(check(&s, "k", limit).await.unwrap().unwrap_err().retry_after(), 30.minutes());
            s.remove("k").await.unwrap();
            assert!(check(&s, "k", limit).await.unwrap().is_ok());
            assert!(attempt(&s, "never", Limit::per_day(0)).await.unwrap().is_err());
            assert!(attempt(&s, "uneven", Limit::per_second(14)).await.unwrap().is_ok());
        })
        .await;
    }

    #[tokio::test]
    async fn attempts_at_the_same_moment_all_count() {
        let s = Arc::new(MemoryRateLimits::default());
        let tasks = (0..50).map(|_| {
            let s = s.clone();
            tokio::spawn(async move { attempt(&*s, "k", Limit::per_day(20)).await.unwrap().is_ok() })
        });
        let allowed = futures_util::future::join_all(tasks).await.into_iter().filter(|r| *r.as_ref().unwrap()).count();
        assert_eq!(allowed, 20);
    }

    #[tokio::test]
    async fn a_flood_of_new_keys_does_not_reset_a_busy_one() {
        let s = MemoryRateLimits::default();
        let limit = Limit::per_hour(5);
        for _ in 0..5 {
            attempt(&s, "attacker", limit).await.unwrap().unwrap();
        }
        for i in 0..MAX_KEYS + 10 {
            attempt(&s, &format!("k{i}"), limit).await.unwrap().unwrap();
        }
        assert!(s.keys().len() <= MAX_KEYS);
        assert!(attempt(&s, "attacker", limit).await.unwrap().is_err());
    }

    #[test]
    fn becomes_a_429() {
        let limited = TooManyAttempts { limit: Limit::per_minute(1), retry_after: 1500.milliseconds() };
        let e: Error = limited.into();
        assert_eq!((e.status().as_u16(), e.message()), (429, "Too many attempts. Please try again in 2 seconds."));
        assert!(e.is::<TooManyAttempts>());
        let hour = TooManyAttempts { limit: Limit::per_day(1), retry_after: 3.hours() };
        assert_eq!(hour.to_string(), "Too many attempts. Please try again in 3 hours.");
    }
}
