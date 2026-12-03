//! The app clock: the time the cache and other time-based features use.
//!
//! In production it is the system clock. Inside a test run with
//! `#[chyabrung::test]`, [`travel`] moves it forward, so tests don't sleep.

use std::future::Future;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

tokio::task_local! {
    static OFFSET: Arc<AtomicI64>;
}

fn offset_ms() -> i64 {
    OFFSET.try_with(|o| o.load(Ordering::Relaxed)).unwrap_or(0)
}

/// The current time.
pub fn now() -> SystemTime {
    let offset = offset_ms();
    let real = SystemTime::now();
    if offset >= 0 {
        real + Duration::from_millis(offset as u64)
    } else {
        real - Duration::from_millis(offset.unsigned_abs())
    }
}

/// The current time in milliseconds since 1970.
pub fn now_ms() -> i64 {
    now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Move the clock forward by `by`, for the rest of the current test.
///
/// # Panics
///
/// Outside a test run with `#[chyabrung::test]`.
pub fn travel(by: Duration) {
    let ms = i64::try_from(by.as_millis()).unwrap_or(i64::MAX);
    if OFFSET.try_with(|o| o.fetch_add(ms, Ordering::Relaxed)).is_err() {
        panic!("`travel` moves the test clock: mark the test with #[chyabrung::test]");
    }
}

/// Run `fut` with its own movable clock (what `#[chyabrung::test]` does).
pub async fn with_test_clock<F: Future>(fut: F) -> F::Output {
    OFFSET.scope(Arc::new(AtomicI64::new(0)), fut).await
}

pub(crate) fn capture() -> Option<Arc<AtomicI64>> {
    OFFSET.try_with(Arc::clone).ok()
}

pub(crate) async fn scope<F: Future>(clock: Option<Arc<AtomicI64>>, fut: F) -> F::Output {
    match clock {
        Some(c) => OFFSET.scope(c, fut).await,
        None => fut.await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn travel_moves_only_the_test_clock() {
        let before = now_ms();
        with_test_clock(async {
            travel(Duration::from_secs(3600));
            assert!(now_ms() - before >= 3_600_000);
        })
        .await;
        assert!(now_ms() - before < 3_600_000);
    }
}
