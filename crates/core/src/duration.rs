//! Readable lengths of time: `30.seconds()`, `10.minutes()`, `7.days()`, `1.month()`.
//!
//! ```
//! use chyabrung_core::duration::{DurationExt, DurationParts};
//! use chyabrung_core::time::now;
//! use std::time::Duration;
//!
//! assert_eq!(10.minutes(), Duration::from_secs(600));
//! assert_eq!(1.day(), 24.hours());
//! assert_eq!(2.hours().minutes(30), 150.minutes());
//!
//! let renews_at = now().plus(1.month());
//! ```
//!
//! Months and years have no fixed length, so they give a [`Span`]. Everything
//! shorter is a plain [`Duration`]. Dates accept both.

use crate::time::{now, Span, Timestamp, ZonedDateTime};
use std::time::Duration;

/// Turn a whole number into a length of time.
///
/// # Panics
///
/// If the number is negative: for an earlier time write `now().minus(3.days())`.
/// A number from outside needs a check first.
pub trait DurationExt: Sized {
    /// This many milliseconds.
    fn milliseconds(self) -> Duration;
    /// This many seconds.
    fn seconds(self) -> Duration;
    /// This many minutes.
    fn minutes(self) -> Duration;
    /// This many hours.
    fn hours(self) -> Duration;
    /// This many days.
    fn days(self) -> Duration;
    /// This many weeks.
    fn weeks(self) -> Duration;
    /// This many calendar months: `now().plus(3.months())`.
    fn months(self) -> Span;
    /// This many calendar years.
    fn years(self) -> Span;

    /// `1.second()`.
    #[track_caller]
    fn second(self) -> Duration {
        self.seconds()
    }
    /// `1.minute()`.
    #[track_caller]
    fn minute(self) -> Duration {
        self.minutes()
    }
    /// `1.hour()`.
    #[track_caller]
    fn hour(self) -> Duration {
        self.hours()
    }
    /// `1.day()`.
    #[track_caller]
    fn day(self) -> Duration {
        self.days()
    }
    /// `1.week()`.
    #[track_caller]
    fn week(self) -> Duration {
        self.weeks()
    }
    /// `1.month()`.
    #[track_caller]
    fn month(self) -> Span {
        self.months()
    }
    /// `1.year()`.
    #[track_caller]
    fn year(self) -> Span {
        self.years()
    }
}

#[track_caller]
fn positive(n: impl TryInto<u64>) -> u64 {
    match n.try_into() {
        Ok(n) => n,
        Err(_) => panic!("a length of time cannot be negative; for an earlier time write `minus(3.days())`"),
    }
}

fn seconds(n: u64, each: u64) -> Duration {
    Duration::from_secs(n.saturating_mul(each))
}

macro_rules! duration_ext {
    ($($t:ty),*) => {$(
        impl DurationExt for $t {
            #[track_caller]
            fn milliseconds(self) -> Duration {
                Duration::from_millis(positive(self))
            }
            #[track_caller]
            fn seconds(self) -> Duration {
                seconds(positive(self), 1)
            }
            #[track_caller]
            fn minutes(self) -> Duration {
                seconds(positive(self), 60)
            }
            #[track_caller]
            fn hours(self) -> Duration {
                seconds(positive(self), 3_600)
            }
            #[track_caller]
            fn days(self) -> Duration {
                seconds(positive(self), 86_400)
            }
            #[track_caller]
            fn weeks(self) -> Duration {
                seconds(positive(self), 604_800)
            }
            #[track_caller]
            fn months(self) -> Span {
                Span::of_months(positive(self))
            }
            #[track_caller]
            fn years(self) -> Span {
                Span::of_months(positive(self).saturating_mul(12))
            }
        }
    )*};
}

duration_ext!(i32, i64, u32, u64, usize);

/// Add smaller parts to a length of time: `2.hours().minutes(30)`.
pub trait DurationParts {
    /// Add days.
    fn days(self, n: u64) -> Duration;
    /// Add hours.
    fn hours(self, n: u64) -> Duration;
    /// Add minutes.
    fn minutes(self, n: u64) -> Duration;
    /// Add seconds.
    fn seconds(self, n: u64) -> Duration;
}

impl DurationParts for Duration {
    fn days(self, n: u64) -> Duration {
        self.saturating_add(seconds(n, 86_400))
    }
    fn hours(self, n: u64) -> Duration {
        self.saturating_add(seconds(n, 3_600))
    }
    fn minutes(self, n: u64) -> Duration {
        self.saturating_add(seconds(n, 60))
    }
    fn seconds(self, n: u64) -> Duration {
        self.saturating_add(seconds(n, 1))
    }
}

/// How long to wait or keep something: a length of time (`10.minutes()`,
/// `1.month()`) or the moment it ends (`now().end_of_day()?`).
pub trait Lifetime: Send {
    /// The time left from now. Zero for a moment that has passed.
    fn time_left(self) -> Duration;
}

impl Lifetime for Duration {
    fn time_left(self) -> Duration {
        self
    }
}
impl Lifetime for Span {
    fn time_left(self) -> Duration {
        now().checked_add(self).map(Lifetime::time_left).unwrap_or(Duration::MAX)
    }
}
impl Lifetime for Timestamp {
    fn time_left(self) -> Duration {
        std::time::SystemTime::from(self).duration_since(crate::clock::now()).unwrap_or_default()
    }
}
impl Lifetime for ZonedDateTime {
    fn time_left(self) -> Duration {
        self.timestamp().time_left()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units() {
        assert_eq!(90.seconds(), Duration::from_secs(90));
        assert_eq!(2.hours(), Duration::from_secs(7200));
        assert_eq!(1.week(), 7.days());
        assert_eq!(250.milliseconds(), Duration::from_millis(250));
        assert_eq!(2.hours().minutes(30).seconds(5), Duration::from_secs(9005));
        assert_eq!(u64::MAX.weeks(), Duration::from_secs(u64::MAX));
    }

    #[test]
    fn negative_lengths_say_so() {
        for make in [|| (-3).days(), || (-1i64).milliseconds(), || (-1).month().time_left(), || (-2i64).years().time_left()] {
            let e = std::panic::catch_unwind(make).unwrap_err();
            assert!(e.downcast_ref::<&str>().unwrap().contains("cannot be negative"));
        }
        assert_eq!(0.days(), Duration::ZERO);
    }

    #[tokio::test]
    async fn lifetimes_from_lengths_and_moments() {
        crate::test_run::scope(async {
            crate::clock::travel_to("2026-01-31T10:00:00Z".parse::<Timestamp>().unwrap());
            assert_eq!(5.minutes().time_left(), Duration::from_secs(300));
            assert_eq!(1.month().time_left(), 28.days());
            assert_eq!(now().plus(1.hour()).time_left(), 1.hour());
            assert_eq!(now().minus(1.hour()).timestamp().time_left(), Duration::ZERO);
        })
        .await;
    }
}
