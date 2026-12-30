//! The app clock: the time every time-based feature uses.
//!
//! In production it is the system clock. Inside a test run with
//! `#[chyabrung::test]`, [`travel`] and [`freeze_time`] control it, so tests
//! don't sleep.

use crate::test_run::TestRun;
use crate::time::{Span, Timestamp, ZonedDateTime};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The current time.
pub fn now() -> SystemTime {
    TestRun::current().and_then(|t| t.frozen_time()).unwrap_or_else(SystemTime::now)
}

/// The current time in milliseconds since 1970.
pub fn now_ms() -> i64 {
    now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Like [`Instant::now`], moved along with the test clock.
pub fn instant() -> Instant {
    let real = Instant::now();
    let Some(frozen) = TestRun::current().and_then(|t| t.frozen_time()) else { return real };
    match frozen.duration_since(SystemTime::now()) {
        Ok(ahead) => real.checked_add(ahead).unwrap_or(real),
        Err(behind) => real.checked_sub(behind.duration()).unwrap_or(real),
    }
}

fn test_clock(helper: &str) -> Arc<TestRun> {
    match TestRun::current() {
        Some(t) => t,
        None => panic!("`{helper}` moves the test clock: mark the test with #[chyabrung::test]"),
    }
}

/// Move the clock forward: `travel(5.minutes())`, `travel(1.month())`. Time
/// stands still from then on, until [`travel_back`].
///
/// # Panics
///
/// Outside a test run with `#[chyabrung::test]`.
pub fn travel(by: impl Into<Span>) {
    let test = test_clock("travel");
    test.freeze(Some(ZonedDateTime::now().plus(by).timestamp().into()));
}

/// Move the clock to a moment and stop it there. Panics like [`travel`].
pub fn travel_to(time: impl Into<Timestamp>) {
    test_clock("travel_to").freeze(Some(time.into().into()));
}

/// Return to the present, where time moves again. Panics like [`travel`].
pub fn travel_back() {
    test_clock("travel_back").freeze(None);
}

/// Stop the clock where it is. Panics like [`travel`].
pub fn freeze_time() {
    test_clock("freeze_time").freeze(Some(now()));
}

/// Stop the clock at the start of the current second, so a time that was
/// stored (to the second) equals `now()`. Panics like [`travel`].
pub fn freeze_second() {
    let test = test_clock("freeze_second");
    let secs = now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    test.freeze(Some(UNIX_EPOCH + Duration::from_secs(secs)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::duration::DurationExt;

    #[tokio::test]
    async fn travel_moves_only_the_test_clock() {
        let before = now_ms();
        crate::test_run::scope(async {
            travel(1.hour());
            let there = now_ms();
            assert!(there - before >= 3_600_000);
            std::thread::sleep(5.milliseconds());
            assert_eq!(now_ms(), there, "time stands still");
            assert!(instant() > Instant::now() + 59.minutes());
            travel_to("2030-01-01T00:00:00Z".parse::<Timestamp>().unwrap());
            assert_eq!(crate::time::today().to_string(), "2030-01-01");
            travel_back();
            assert!(now_ms() - before < 3_600_000);
            freeze_second();
            assert_eq!(now_ms() % 1000, 0);
        })
        .await;
        assert!(now_ms() - before < 3_600_000);
    }
}
