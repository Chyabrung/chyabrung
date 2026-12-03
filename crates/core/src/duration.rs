//! Readable durations: `30.seconds()`, `10.minutes()`, `2.hours()`, `7.days()`.
//!
//! ```
//! use chyabrung_core::duration::DurationExt;
//! use std::time::Duration;
//!
//! assert_eq!(10.minutes(), Duration::from_secs(600));
//! assert_eq!(1.days(), 24.hours());
//! ```

use std::time::Duration;

/// Turn a whole number into a [`Duration`].
pub trait DurationExt {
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
}

macro_rules! duration_ext {
    ($($t:ty),*) => {$(
        impl DurationExt for $t {
            fn milliseconds(self) -> Duration {
                Duration::from_millis(u64::try_from(self).unwrap_or(0))
            }
            fn seconds(self) -> Duration {
                Duration::from_secs(u64::try_from(self).unwrap_or(0))
            }
            fn minutes(self) -> Duration {
                self.seconds() * 60
            }
            fn hours(self) -> Duration {
                self.minutes() * 60
            }
            fn days(self) -> Duration {
                self.hours() * 24
            }
            fn weeks(self) -> Duration {
                self.days() * 7
            }
        }
    )*};
}

duration_ext!(i32, i64, u32, u64, usize);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units() {
        assert_eq!(90.seconds(), Duration::from_secs(90));
        assert_eq!(2.hours(), Duration::from_secs(7200));
        assert_eq!(1.weeks(), 7.days());
        assert_eq!((-5).seconds(), Duration::ZERO);
        assert_eq!(250.milliseconds(), Duration::from_millis(250));
    }
}
