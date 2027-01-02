//! Dates and times.
//!
//! ```
//! use chyabrung_core::prelude::*;
//!
//! # fn main() -> Result<()> {
//! let trial_ends = now().plus(2.weeks());
//! assert!(trial_ends.is_future());
//! assert_eq!(trial_ends.for_humans(), "in 2 weeks");
//!
//! let meeting = civil::date(2026, 10, 5).at(14, 30, 0, 0).in_tz("America/Chicago")?;
//! assert_eq!(meeting.format("%B %-d, %Y at %H:%M"), "October 5, 2026 at 14:30");
//! assert_eq!(meeting.in_tz("Asia/Kathmandu")?.format("%H:%M"), "01:15");
//! # Ok(()) }
//! ```
//!
//! | Type | For |
//! |---|---|
//! | [`Timestamp`] | a moment, the same everywhere: `created_at`, `expires_at` |
//! | [`Date`] | a day without a time: a birthday, a due date |
//! | [`ZonedDateTime`] | a moment on the clocks of one timezone; what [`now`] returns |
//! | [`BsDate`] | a day in Bikram Sambat, the calendar of Nepal: `today().to_bs()?` |
//!
//! [`now`] and [`today`] are in UTC and follow the test clock, so tests can
//! `travel(31.days())`.

mod bs;
mod nepali;

pub use bs::BsDate;

use crate::openapi::{Components, ToSchema};
use jiff::civil as jc;
use jiff::tz::TimeZone;
use jiff::Zoned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;
use std::time::{Duration, SystemTime};

/// A day of the week: `now().weekday() == Weekday::Monday`.
pub use jiff::civil::Weekday;
/// What to round to: `now().round(Unit::Minute)?`.
pub use jiff::Unit;

type Result<T> = std::result::Result<T, TimeError>;

/// The current time, in UTC.
pub fn now() -> ZonedDateTime {
    ZonedDateTime::now()
}

/// Today's date, in UTC. For a user's own day: `now().in_tz("Asia/Kathmandu")?.date()`.
pub fn today() -> Date {
    now().date()
}

/// Days and times without a timezone.
pub mod civil {
    pub use super::{Date, DateTime};

    /// The day `year`-`month`-`day`: `civil::date(2026, 10, 5)`.
    ///
    /// # Panics
    ///
    /// If there is no such day. For numbers from outside use [`Date::new`].
    #[track_caller]
    pub fn date(year: i32, month: i32, day: i32) -> Date {
        match Date::new(year, month, day) {
            Ok(d) => d,
            Err(e) => panic!("{e}"),
        }
    }
}

/// A date or time that can't be read or doesn't exist. The message says why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeError(String);

impl fmt::Display for TimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for TimeError {}

fn out_of_range(_: jiff::Error) -> TimeError {
    TimeError("the result is outside the years -9999 to 9999".into())
}

/// A length of time on the calendar: `1.month()`, `1.year()`, `1.month().days(3)`.
///
/// Shorter times (`5.minutes()`, `3.days()`) are plain [`Duration`]s, which
/// every method taking a `Span` accepts too.
#[derive(Debug, Clone, Copy)]
pub struct Span {
    months: i64,
    days: i64,
    secs: i64,
    nanos: i64,
}

impl Span {
    pub(crate) fn of_months(n: u64) -> Self {
        Self { months: i64::try_from(n).unwrap_or(i64::MAX), days: 0, secs: 0, nanos: 0 }
    }

    /// Add days.
    pub fn days(mut self, n: u64) -> Self {
        self.days = self.days.saturating_add_unsigned(n);
        self
    }
    /// Add hours.
    pub fn hours(mut self, n: u64) -> Self {
        self.secs = self.secs.saturating_add_unsigned(n.saturating_mul(3_600));
        self
    }
    /// Add minutes.
    pub fn minutes(mut self, n: u64) -> Self {
        self.secs = self.secs.saturating_add_unsigned(n.saturating_mul(60));
        self
    }
    /// Add seconds.
    pub fn seconds(mut self, n: u64) -> Self {
        self.secs = self.secs.saturating_add_unsigned(n);
        self
    }

    /// Whole months in it.
    pub fn get_months(&self) -> i64 {
        self.months
    }
    /// Whole days in it, on top of the months.
    pub fn get_days(&self) -> i64 {
        self.days
    }
    /// Hours left after the days.
    pub fn get_hours(&self) -> i64 {
        self.secs / 3_600
    }
    /// Minutes left after the hours.
    pub fn get_minutes(&self) -> i64 {
        self.secs / 60 % 60
    }
    /// Seconds left after the minutes.
    pub fn get_seconds(&self) -> i64 {
        self.secs % 60
    }

    fn to_jiff(self) -> std::result::Result<jiff::Span, jiff::Error> {
        jiff::Span::new().try_months(self.months)?.try_days(self.days)?.try_seconds(self.secs)?.try_nanoseconds(self.nanos)
    }
}

/// Whole days in a duration count as calendar days.
impl From<Duration> for Span {
    fn from(d: Duration) -> Self {
        let s = d.as_secs();
        Self { months: 0, days: (s / 86_400) as i64, secs: (s % 86_400) as i64, nanos: d.subsec_nanos().into() }
    }
}

/// A moment, the same everywhere in the world: `created_at`, `expires_at`.
///
/// ```ignore
/// #[model]
/// pub struct Post {
///     pub id: i64,
///     pub created_at: Option<Timestamp>,
///     pub updated_at: Option<Timestamp>,
/// }
///
/// let post = Post::find(1).await?;
/// if let Some(t) = post.created_at {
///     t.format("%d %b %Y");     // 01 May 2024
///     t.for_humans();           // 3 days ago
///     t < now();                // true
/// }
/// ```
///
/// It is stored and sent as RFC 3339 text to the second
/// (`2024-05-01T10:00:00Z`), and reads the formats every supported database
/// returns. It has no timezone: formatting, `is_today()` and the like use
/// UTC. For a user's own clock use [`in_tz`](Self::in_tz) first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(jiff::Timestamp);

/// A moment on the clocks of one timezone, for showing times and for
/// calendar math.
///
/// Adding days, weeks, months or years keeps the time on the clock, also
/// when daylight saving time starts or ends in between.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ZonedDateTime(Zoned);

/// A day without a time: a birthday, a due date. Written `2026-10-05`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date(jc::Date);

/// A day and a time that is not in a timezone yet:
/// `civil::date(2026, 10, 5).at(14, 30, 0, 0).in_tz("Asia/Kathmandu")?`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DateTime(jc::DateTime);

fn zone(name: &str) -> Result<TimeZone> {
    TimeZone::get(name).map_err(|_| TimeError(format!("`{name}` is not a timezone (expected a name like Asia/Kathmandu or UTC)")))
}

/// Whether there is a timezone called `name` (`Asia/Kathmandu`, `UTC`).
pub fn is_timezone(name: &str) -> bool {
    zone(name).is_ok()
}

/// `%c`, `%x` and `%r` written out. Without this, `%x` is `2026 M10 5`.
fn expand(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        match (c, if c == '%' { chars.next() } else { None }) {
            ('%', Some('c')) => out.push_str("%a, %d %b %Y %H:%M:%S"),
            ('%', Some('x')) => out.push_str("%d %b %Y"),
            ('%', Some('r')) => out.push_str("%-I:%M:%S %p"),
            (c, next) => out.extend([Some(c), next].into_iter().flatten()),
        }
    }
    out
}

fn write_format(pattern: &str, z: &Zoned) -> Result<String> {
    jiff::fmt::strtime::format(expand(pattern), z)
        .map_err(|_| TimeError(format!("`{pattern}` is not a date format (expected e.g. `%d %b %Y`)")))
}

/// Methods every date and time type has. `$z` gives its [`Zoned`].
macro_rules! shared {
    ($t:ty, $z:expr) => {
        impl $t {
            fn zoned(&self) -> Zoned {
                let z: fn(&$t) -> Zoned = $z;
                z(self)
            }

            /// Format with `%` directives: `format("%B %-d, %Y")` gives
            /// `October 5, 2026`. The common ones: `%Y` year, `%m` month,
            /// `%d` day, `%H:%M` time, `%b` / `%B` month name, `%a` / `%A`
            /// weekday name, `%Z` timezone; `%-d` leaves out the zero.
            ///
            /// # Panics
            ///
            /// If the pattern has a directive that doesn't exist.
            #[track_caller]
            pub fn format(&self, pattern: &str) -> String {
                match self.try_format(pattern) {
                    Ok(s) => s,
                    Err(e) => panic!("{e}"),
                }
            }
            /// [`format`](Self::format) for a pattern from outside, with an error instead of a panic.
            pub fn try_format(&self, pattern: &str) -> Result<String> {
                write_format(pattern, &self.zoned())
            }
            /// [`format`](Self::format) in Nepali: `format_nepali("%Y %B %-d, %A")`
            /// gives `२०२६ अक्टोबर ५, सोमबार`. It stays an AD date.
            ///
            /// # Panics
            ///
            /// Like [`format`](Self::format).
            #[track_caller]
            pub fn format_nepali(&self, pattern: &str) -> String {
                match self.try_format_nepali(pattern) {
                    Ok(s) => s,
                    Err(e) => panic!("{e}"),
                }
            }
            /// [`format_nepali`](Self::format_nepali) for a pattern from outside, with an error instead of a panic.
            pub fn try_format_nepali(&self, pattern: &str) -> Result<String> {
                nepali::format(pattern, &self.zoned())
            }
            /// The day in words: `fifth October two thousand twenty-six`.
            pub fn in_words(&self) -> String {
                let z = self.zoned();
                crate::number::day_in_words(z.year().into(), &z.strftime("%B").to_string(), z.day().into())
            }
            /// The day in Nepali words: `सन् दुई हजार छब्बीस अक्टोबर पाँच`.
            pub fn in_nepali_words(&self) -> String {
                nepali::in_words(&self.zoned())
            }

            /// The year.
            pub fn year(&self) -> i32 {
                self.zoned().year().into()
            }
            /// The month, 1 to 12.
            pub fn month(&self) -> i32 {
                self.zoned().month().into()
            }
            /// The day of the month, 1 to 31.
            pub fn day(&self) -> i32 {
                self.zoned().day().into()
            }
            /// The day of the week.
            pub fn weekday(&self) -> Weekday {
                self.zoned().weekday()
            }

            /// This much later: `plus(1.week())`, `plus(2.hours().minutes(30))`,
            /// `plus(1.month())`. A month after January 31 is the last day of
            /// February.
            ///
            /// # Panics
            ///
            /// If the result is after the year 9999. For lengths of time from
            /// outside use [`checked_add`](Self::checked_add).
            #[track_caller]
            pub fn plus(&self, time: impl Into<Span>) -> Self {
                match self.checked_add(time) {
                    Ok(t) => t,
                    Err(e) => panic!("{e}"),
                }
            }
            /// This much earlier: `minus(3.days())`. Panics like [`plus`](Self::plus).
            #[track_caller]
            pub fn minus(&self, time: impl Into<Span>) -> Self {
                match self.checked_sub(time) {
                    Ok(t) => t,
                    Err(e) => panic!("{e}"),
                }
            }

            /// Whether it is Saturday or Sunday.
            pub fn is_weekend(&self) -> bool {
                matches!(self.weekday(), Weekday::Saturday | Weekday::Sunday)
            }
            /// Whether it is Monday to Friday.
            pub fn is_weekday(&self) -> bool {
                !self.is_weekend()
            }
            /// Whether it is today.
            pub fn is_today(&self) -> bool {
                self.days_from_today() == 0
            }
            /// Whether it is tomorrow.
            pub fn is_tomorrow(&self) -> bool {
                self.days_from_today() == 1
            }
            /// Whether it is yesterday.
            pub fn is_yesterday(&self) -> bool {
                self.days_from_today() == -1
            }
            fn days_from_today(&self) -> i64 {
                let z = self.zoned();
                let today = Zoned::new(current(), z.time_zone().clone()).date();
                days_between(today, z.date())
            }
        }

        impl fmt::Debug for $t {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(self, f)
            }
        }
        impl Serialize for $t {
            fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
                s.collect_str(self)
            }
        }
        impl From<&$t> for $t {
            fn from(v: &$t) -> Self {
                v.to_owned()
            }
        }
    };
}

shared!(Timestamp, |t| t.0.to_zoned(TimeZone::UTC));
shared!(ZonedDateTime, |t| t.0.clone());
shared!(Date, |t| midnight(t.0));

/// Midnight UTC. The first and last day of the calendar have none (9999-12-31,
/// often used for "never ends"), so they get midnight on clocks that do.
fn midnight(d: jc::Date) -> Zoned {
    d.to_zoned(TimeZone::UTC).unwrap_or_else(|_| {
        let (end, edge) = if d.year() < 0 { (jiff::Timestamp::MIN, jiff::tz::Offset::MIN) } else { (jiff::Timestamp::MAX, jiff::tz::Offset::MAX) };
        let zone = TimeZone::fixed(edge);
        d.to_zoned(zone.clone()).unwrap_or_else(|_| end.to_zoned(zone))
    })
}

fn current() -> jiff::Timestamp {
    jiff::Timestamp::try_from(crate::clock::now()).unwrap_or(jiff::Timestamp::UNIX_EPOCH)
}

fn days_between(from: jc::Date, to: jc::Date) -> i64 {
    from.duration_until(to).as_secs() / 86_400
}

/// Whole months from one time to another, the way `plus(1.month())` adds them:
/// January 31 to February 28 is one. `number` is how many months the calendar
/// shows between the two, and `add` gives the first time that many months later.
fn whole_months<T: PartialOrd>(number: i64, to: &T, add: impl FnOnce(jiff::Span) -> Option<T>) -> i64 {
    let too_far = match jiff::Span::new().try_months(number).ok().and_then(add) {
        Some(reached) if number > 0 => reached > *to,
        Some(reached) => reached < *to,
        None => true,
    };
    if too_far {
        number - number.signum()
    } else {
        number
    }
}

fn months_between_days(from: jc::Date, to: jc::Date) -> i64 {
    let number = |d: jc::Date| i64::from(d.year()) * 12 + i64::from(d.month());
    whole_months(number(to) - number(from), &to, |span| from.checked_add(span).ok())
}

/// On the clocks of `from`.
fn months_between(from: &Zoned, to: jiff::Timestamp) -> i64 {
    let to = to.to_zoned(from.time_zone().clone());
    let number = |z: &Zoned| i64::from(z.year()) * 12 + i64::from(z.month());
    whole_months(number(&to) - number(from), &to, |span| from.checked_add(span).ok())
}

/// Methods of the types that are a moment.
macro_rules! moment {
    ($t:ty, $wrap:expr) => {
        impl $t {
            fn from_zoned(z: Zoned) -> Self {
                let wrap: fn(Zoned) -> $t = $wrap;
                wrap(z)
            }

            /// The same moment on the clocks of a timezone: `in_tz("America/Chicago")?`.
            pub fn in_tz(&self, timezone: &str) -> Result<ZonedDateTime> {
                Ok(ZonedDateTime(self.zoned().with_time_zone(zone(timezone)?)))
            }
            /// The day it is on.
            pub fn date(&self) -> Date {
                Date(self.zoned().date())
            }
            /// The hour, 0 to 23.
            pub fn hour(&self) -> i32 {
                self.zoned().hour().into()
            }
            /// The minute, 0 to 59.
            pub fn minute(&self) -> i32 {
                self.zoned().minute().into()
            }
            /// The second, 0 to 59.
            pub fn second(&self) -> i32 {
                self.zoned().second().into()
            }

            /// [`plus`](Self::plus) with an error instead of a panic.
            pub fn checked_add(&self, time: impl Into<Span>) -> Result<Self> {
                time.into().to_jiff().and_then(|s| self.zoned().checked_add(s)).map(Self::from_zoned).map_err(out_of_range)
            }
            /// [`minus`](Self::minus) with an error instead of a panic.
            pub fn checked_sub(&self, time: impl Into<Span>) -> Result<Self> {
                time.into().to_jiff().and_then(|s| self.zoned().checked_sub(s)).map(Self::from_zoned).map_err(out_of_range)
            }

            /// The first moment of the day.
            pub fn start_of_day(&self) -> Result<Self> {
                self.zoned().start_of_day().map(Self::from_zoned).map_err(out_of_range)
            }
            /// The last moment of the day.
            pub fn end_of_day(&self) -> Result<Self> {
                self.zoned().end_of_day().map(Self::from_zoned).map_err(out_of_range)
            }
            /// The same time on the first day of the month.
            pub fn first_of_month(&self) -> Result<Self> {
                self.zoned().first_of_month().map(Self::from_zoned).map_err(out_of_range)
            }
            /// The same time on the last day of the month.
            pub fn last_of_month(&self) -> Result<Self> {
                self.zoned().last_of_month().map(Self::from_zoned).map_err(out_of_range)
            }
            /// Rounded to the nearest whole unit: `round(Unit::Minute)?`.
            pub fn round(&self, unit: Unit) -> Result<Self> {
                self.zoned()
                    .round(unit)
                    .map(Self::from_zoned)
                    .map_err(|_| TimeError("can only round to a day, an hour or something shorter".into()))
            }

            /// Whether it has passed.
            pub fn is_past(&self) -> bool {
                self.zoned().timestamp() < current()
            }
            /// Whether it is still to come.
            pub fn is_future(&self) -> bool {
                self.zoned().timestamp() > current()
            }
            /// Whether both are on the same day, on this one's clocks.
            pub fn is_same_day(&self, other: impl Into<Timestamp>) -> bool {
                let z = self.zoned();
                other.into().0.to_zoned(z.time_zone().clone()).date() == z.date()
            }
            /// Whether it is from `start` to `end`, both included.
            pub fn is_between(&self, start: impl Into<Timestamp>, end: impl Into<Timestamp>) -> bool {
                let t = self.zoned().timestamp();
                start.into().0 <= t && t <= end.into().0
            }

            fn whole(&self, other: impl Into<Timestamp>, largest: Unit) -> jiff::Span {
                let z = self.zoned();
                let other = other.into().0.to_zoned(z.time_zone().clone());
                z.until((largest, &other)).unwrap_or_default()
            }
            /// Whole years until `other`; negative if `other` is earlier.
            pub fn diff_in_years(&self, other: impl Into<Timestamp>) -> i64 {
                self.diff_in_months(other) / 12
            }
            /// Whole months until `other`; negative if `other` is earlier.
            /// January 31 to February 28 is one, as with [`plus`](Self::plus).
            pub fn diff_in_months(&self, other: impl Into<Timestamp>) -> i64 {
                months_between(&self.zoned(), other.into().0)
            }
            /// Whole days until `other`; negative if `other` is earlier.
            pub fn diff_in_days(&self, other: impl Into<Timestamp>) -> i64 {
                self.whole(other, Unit::Day).get_days().into()
            }
            /// Whole hours until `other`; negative if `other` is earlier.
            pub fn diff_in_hours(&self, other: impl Into<Timestamp>) -> i64 {
                self.diff_in_seconds(other) / 3_600
            }
            /// Whole minutes until `other`; negative if `other` is earlier.
            pub fn diff_in_minutes(&self, other: impl Into<Timestamp>) -> i64 {
                self.diff_in_seconds(other) / 60
            }
            /// Whole seconds until `other`; negative if `other` is earlier.
            pub fn diff_in_seconds(&self, other: impl Into<Timestamp>) -> i64 {
                self.zoned().timestamp().duration_until(other.into().0).as_secs()
            }
            /// The time until `other` in days, hours, minutes and seconds,
            /// for a countdown. Negative parts if `other` is earlier.
            pub fn until(&self, other: impl Into<Timestamp>) -> Span {
                let s = self.whole(other, Unit::Day);
                Span {
                    months: 0,
                    days: s.get_days().into(),
                    secs: i64::from(s.get_hours()) * 3_600 + s.get_minutes() * 60 + s.get_seconds(),
                    nanos: 0,
                }
            }
            /// The time since `other`, like [`until`](Self::until).
            pub fn since(&self, other: impl Into<Timestamp>) -> Span {
                let s = self.until(other);
                Span { months: 0, days: -s.days, secs: -s.secs, nanos: 0 }
            }

            /// In words: `just now`, `3 minutes ago`, `in 4 weeks`.
            pub fn for_humans(&self) -> String {
                match self.distance() {
                    (_, "", _) => "just now".into(),
                    (1, unit, future) => ago(format!("1 {unit}"), future),
                    (n, unit, future) => ago(format!("{n} {unit}s"), future),
                }
            }
            /// In short: `now`, `3m ago`, `in 4w`.
            pub fn compact_for_humans(&self) -> String {
                match self.distance() {
                    (_, "", _) => "now".into(),
                    (n, "month", future) => ago(format!("{n}mo"), future),
                    (n, unit, future) => ago(format!("{n}{}", &unit[..1]), future),
                }
            }
            /// The largest unit to or from now, how many, and whether it is
            /// in the future.
            fn distance(&self) -> (i64, &'static str, bool) {
                let ms = self.zoned().timestamp().duration_since(current()).as_millis();
                let (future, secs) = (ms > 0, ((ms.abs() + 500) / 1_000) as i64);
                let (n, unit) = match secs {
                    s if s < 45 => (0, ""),
                    s if s < 3_600 => ((s / 60).max(1), "minute"),
                    s if s < 86_400 => (s / 3_600, "hour"),
                    s if s < 604_800 => (s / 86_400, "day"),
                    s => {
                        // From now by whole seconds, so `now().plus(1.month())` still is a full month a moment later.
                        let now = current().to_zoned(TimeZone::UTC);
                        let step = jiff::SignedDuration::from_secs(s);
                        let then = if future { now.checked_add(step) } else { now.checked_sub(step) };
                        match then.map_or(0, |t| months_between(&now, t.timestamp()).abs()) {
                            0 => (s / 604_800, "week"),
                            m if m < 12 => (m, "month"),
                            m => (m / 12, "year"),
                        }
                    }
                };
                (n, unit, future)
            }
        }
    };
}

fn ago(words: String, future: bool) -> String {
    if future {
        format!("in {words}")
    } else {
        format!("{words} ago")
    }
}

moment!(Timestamp, |z| Timestamp(z.timestamp()));
moment!(ZonedDateTime, ZonedDateTime);

impl Timestamp {
    /// The current time.
    pub fn now() -> Self {
        Self(current())
    }
    /// The moment this many seconds after 1970 began (a Unix timestamp).
    pub fn from_second(seconds: i64) -> Result<Self> {
        jiff::Timestamp::from_second(seconds).map(Self).map_err(out_of_range)
    }
    /// Seconds since 1970 began (a Unix timestamp).
    pub fn as_second(&self) -> i64 {
        self.0.as_second()
    }
    /// Milliseconds since 1970 began, what JavaScript's `new Date()` takes.
    pub fn as_millisecond(&self) -> i64 {
        self.0.as_millisecond()
    }
    /// Read a time written in your own format. Without an offset (`%z`) it is
    /// taken as UTC.
    pub fn strptime(pattern: &str, text: &str) -> Result<Self> {
        if let Ok(t) = jiff::fmt::strtime::parse(pattern, text).and_then(|parts| parts.to_timestamp()) {
            return Ok(Self(t));
        }
        DateTime::strptime(pattern, text)?.in_tz("UTC").map(Into::into)
    }
}

impl ZonedDateTime {
    /// The current time, in UTC (the same as [`now`]).
    pub fn now() -> Self {
        Self(current().to_zoned(TimeZone::UTC))
    }
    /// The moment, without the timezone.
    pub fn timestamp(&self) -> Timestamp {
        Timestamp(self.0.timestamp())
    }
    /// The name of the timezone, or its offset (`+05:45`) if it has no name.
    pub fn timezone(&self) -> String {
        self.0.time_zone().iana_name().map_or_else(|| self.0.strftime("%:z").to_string(), Into::into)
    }
}

impl DateTime {
    /// The moment the clocks of a timezone show this. In the hour that clocks
    /// skip or repeat for daylight saving time, the later or first one.
    pub fn in_tz(&self, timezone: &str) -> Result<ZonedDateTime> {
        self.0.to_zoned(zone(timezone)?).map(ZonedDateTime).map_err(out_of_range)
    }
    /// The day.
    pub fn date(&self) -> Date {
        Date(self.0.date())
    }
    /// Read a day, with or without a time, written in your own format.
    pub fn strptime(pattern: &str, text: &str) -> Result<Self> {
        let parts = jiff::fmt::strtime::parse(pattern, text).ok();
        parts
            .and_then(|p| p.to_datetime().or_else(|_| p.to_date().map(|d| d.to_datetime(jc::Time::midnight()))).ok())
            .map(Self)
            .ok_or_else(|| TimeError(format!("`{text}` is not a date written like `{pattern}`")))
    }
    /// Whether formatting it gives `text` again (`5/1/2026` is not `%d/%m/%Y`).
    /// A format with an offset can't be checked this way and passes.
    pub(crate) fn is_written(&self, pattern: &str, text: &str) -> bool {
        jiff::fmt::strtime::format(pattern, self.0).map_or(true, |s| s == text)
    }
}

impl Date {
    /// The day `year`-`month`-`day`, or an error if there is no such day.
    pub fn new(year: i32, month: i32, day: i32) -> Result<Self> {
        let narrow = || Some((i16::try_from(year).ok()?, i8::try_from(month).ok()?, i8::try_from(day).ok()?));
        narrow()
            .and_then(|(y, m, d)| jc::Date::new(y, m, d).ok())
            .map(Self)
            .ok_or_else(|| TimeError(format!("there is no day {year:04}-{month:02}-{day:02}")))
    }
    /// This day at a time: hour, minute, second and nanosecond.
    ///
    /// # Panics
    ///
    /// If there is no such time, like 25 o'clock.
    #[track_caller]
    pub fn at(&self, hour: i32, minute: i32, second: i32, nanosecond: i32) -> DateTime {
        let small = |n: i32| i8::try_from(n).unwrap_or(-1);
        match jc::Time::new(small(hour), small(minute), small(second), nanosecond) {
            Ok(t) => DateTime(self.0.to_datetime(t)),
            Err(_) => panic!("there is no time {hour:02}:{minute:02}:{second:02}"),
        }
    }
    /// The first moment of this day in a timezone.
    pub fn in_tz(&self, timezone: &str) -> Result<ZonedDateTime> {
        DateTime(self.0.to_datetime(jc::Time::midnight())).in_tz(timezone)
    }
    /// Read a day written in your own format: `Date::strptime("%d/%m/%Y", "05/10/2026")?`.
    pub fn strptime(pattern: &str, text: &str) -> Result<Self> {
        DateTime::strptime(pattern, text).map(|d| d.date())
    }

    /// [`plus`](Self::plus) with an error instead of a panic.
    pub fn checked_add(&self, time: impl Into<Span>) -> Result<Self> {
        time.into().to_jiff().and_then(|s| self.0.checked_add(s)).map(Self).map_err(out_of_range)
    }
    /// [`minus`](Self::minus) with an error instead of a panic.
    pub fn checked_sub(&self, time: impl Into<Span>) -> Result<Self> {
        time.into().to_jiff().and_then(|s| self.0.checked_sub(s)).map(Self).map_err(out_of_range)
    }
    /// The first day of the month.
    pub fn first_of_month(&self) -> Self {
        Self(self.0.first_of_month())
    }
    /// The last day of the month.
    pub fn last_of_month(&self) -> Self {
        Self(self.0.last_of_month())
    }

    /// Whether it is before today.
    pub fn is_past(&self) -> bool {
        self.days_from_today() < 0
    }
    /// Whether it is after today.
    pub fn is_future(&self) -> bool {
        self.days_from_today() > 0
    }
    /// Whether it is from `start` to `end`, both included.
    pub fn is_between(&self, start: impl Into<Date>, end: impl Into<Date>) -> bool {
        start.into() <= *self && *self <= end.into()
    }
    /// Whole years until `other`; negative if `other` is earlier. An age:
    /// `birthday.diff_in_years(today())`. Someone born on February 29 turns a
    /// year older on February 28 in other years.
    pub fn diff_in_years(&self, other: impl Into<Date>) -> i64 {
        self.diff_in_months(other) / 12
    }
    /// Whole months until `other`; negative if `other` is earlier. January 31
    /// to February 28 is one, as with [`plus`](Self::plus).
    pub fn diff_in_months(&self, other: impl Into<Date>) -> i64 {
        months_between_days(self.0, other.into().0)
    }
    /// Days until `other`; negative if `other` is earlier.
    pub fn diff_in_days(&self, other: impl Into<Date>) -> i64 {
        days_between(self.0, other.into().0)
    }

    /// In words: `today`, `tomorrow`, `3 days ago`, `in 4 weeks`.
    pub fn for_humans(&self) -> String {
        match self.days_from_today() {
            0 => "today".into(),
            1 => "tomorrow".into(),
            -1 => "yesterday".into(),
            _ => self.same_time_as_now().for_humans(),
        }
    }
    /// In short: `today`, `3d ago`, `in 4w`.
    pub fn compact_for_humans(&self) -> String {
        match self.days_from_today() {
            0 => "today".into(),
            _ => self.same_time_as_now().compact_for_humans(),
        }
    }
    fn same_time_as_now(&self) -> Timestamp {
        let time = current().to_zoned(TimeZone::UTC).time();
        let then = self.0.to_datetime(time).to_zoned(TimeZone::UTC).unwrap_or_else(|_| self.zoned());
        Timestamp(then.timestamp())
    }
}

// ---- reading and writing ------------------------------------------------------

fn read_moment(s: &str) -> Option<jiff::Timestamp> {
    let t = s.trim();
    if let Ok(t) = t.parse() {
        return Some(t);
    }
    let local: jc::DateTime = t.parse().ok()?;
    local.to_zoned(TimeZone::UTC).ok().map(|z| z.timestamp())
}

impl FromStr for Timestamp {
    type Err = TimeError;

    /// Reads RFC 3339 (`2024-05-01T10:00:00Z`, `...+02:00`), the database
    /// forms `2024-05-01 10:00:00[.123][+00]` and `2024-05-01T10:00` (taken as
    /// UTC without an offset) and plain dates (`2024-05-01`, midnight UTC).
    fn from_str(s: &str) -> Result<Self> {
        read_moment(s)
            .map(Self)
            .ok_or_else(|| TimeError(format!("`{}` is not a date and time (expected e.g. 2024-05-01T10:00:00Z)", s.trim())))
    }
}

impl FromStr for ZonedDateTime {
    type Err = TimeError;

    /// Reads `2026-10-05T14:30:00-05:00[America/Chicago]`, and everything a
    /// [`Timestamp`] reads, in UTC.
    fn from_str(s: &str) -> Result<Self> {
        let s = s.trim();
        if s.ends_with(']') {
            return s.parse().map(Self).map_err(|_| {
                TimeError(format!("`{s}` is not a date and time (expected e.g. 2026-10-05T14:30:00-05:00[America/Chicago])"))
            });
        }
        s.parse::<Timestamp>().map(Into::into)
    }
}

/// Whether the text after a day is nothing or midnight: ` 00:00:00`,
/// `T00:00:00.000Z`, ` 00:00:00+00`.
fn is_midnight(text: &str) -> bool {
    let Some(time) = text.strip_prefix(['T', ' ']) else { return text.is_empty() };
    let time = ["Z", "+00:00", "+00"].iter().find_map(|zone| time.strip_suffix(zone)).unwrap_or(time);
    let (clock, fraction) = time.split_once('.').unwrap_or((time, "0"));
    matches!(clock, "00:00" | "00:00:00") && !fraction.is_empty() && fraction.bytes().all(|b| b == b'0')
}

impl FromStr for Date {
    type Err = TimeError;

    /// Reads `2026-10-05`. A time after it must be midnight, the way some
    /// databases return dates.
    fn from_str(s: &str) -> Result<Self> {
        let t = s.trim();
        let (day, time) = t.split_at_checked(10).unwrap_or((t, ""));
        let written_in_full = day.len() == 10 && day.bytes().filter(|b| *b == b'-').count() == 2;
        let day = day.parse::<jc::Date>().ok().filter(|_| is_midnight(time) && written_in_full);
        day.map(Self).ok_or_else(|| TimeError(format!("`{t}` is not a date (expected e.g. 2026-10-05)")))
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.strftime("%Y-%m-%dT%H:%M:%SZ"))
    }
}
impl fmt::Display for ZonedDateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if *self.0.time_zone() == TimeZone::UTC {
            return self.timestamp().fmt(f);
        }
        write!(f, "{}[{}]", self.0.strftime("%Y-%m-%dT%H:%M:%S%:z"), self.timezone())
    }
}
impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl fmt::Display for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl fmt::Debug for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

macro_rules! deserialize {
    ($t:ty, $expecting:literal $(, $number:expr)?) => {
        impl<'de> Deserialize<'de> for $t {
            fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
                struct V;
                impl serde::de::Visitor<'_> for V {
                    type Value = $t;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        f.write_str($expecting)
                    }
                    fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<$t, E> {
                        v.parse().map_err(E::custom)
                    }
                    $(
                        fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<$t, E> {
                            let read: fn(i64) -> Result<$t> = $number;
                            read(v).map_err(E::custom)
                        }
                        fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<$t, E> {
                            self.visit_i64(i64::try_from(v).map_err(E::custom)?)
                        }
                    )?
                }
                d.deserialize_any(V)
            }
        }
    };
}
deserialize!(Timestamp, "a date and time like 2024-05-01T10:00:00Z", Timestamp::from_second);
deserialize!(ZonedDateTime, "a date and time like 2026-10-05T14:30:00-05:00[America/Chicago]", |v| Timestamp::from_second(v).map(Into::into));
deserialize!(Date, "a date like 2026-10-05");

macro_rules! schema {
    ($($t:ty => $format:literal),*) => {$(
        impl ToSchema for $t {
            fn schema(_: &mut Components) -> serde_json::Value {
                serde_json::json!({ "type": "string", "format": $format })
            }
        }
    )*};
}
schema!(Timestamp => "date-time", ZonedDateTime => "date-time", Date => "date");

// ---- conversions ---------------------------------------------------------------

impl From<ZonedDateTime> for Timestamp {
    fn from(v: ZonedDateTime) -> Self {
        v.timestamp()
    }
}
impl From<&ZonedDateTime> for Timestamp {
    fn from(v: &ZonedDateTime) -> Self {
        v.timestamp()
    }
}
impl From<Timestamp> for ZonedDateTime {
    fn from(v: Timestamp) -> Self {
        Self(v.0.to_zoned(TimeZone::UTC))
    }
}
impl From<Timestamp> for SystemTime {
    fn from(v: Timestamp) -> Self {
        v.0.into()
    }
}
impl From<SystemTime> for Timestamp {
    fn from(v: SystemTime) -> Self {
        Self(jiff::Timestamp::try_from(v).unwrap_or(jiff::Timestamp::MAX))
    }
}
impl PartialEq<ZonedDateTime> for Timestamp {
    fn eq(&self, other: &ZonedDateTime) -> bool {
        *self == other.timestamp()
    }
}
impl PartialOrd<ZonedDateTime> for Timestamp {
    fn partial_cmp(&self, other: &ZonedDateTime) -> Option<Ordering> {
        self.partial_cmp(&other.timestamp())
    }
}
impl PartialEq<Timestamp> for ZonedDateTime {
    fn eq(&self, other: &Timestamp) -> bool {
        self.timestamp() == *other
    }
}
impl PartialOrd<Timestamp> for ZonedDateTime {
    fn partial_cmp(&self, other: &Timestamp) -> Option<Ordering> {
        self.timestamp().partial_cmp(other)
    }
}

#[cfg(test)]
mod tests;
