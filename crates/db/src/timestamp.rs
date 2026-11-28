//! [`Timestamp`]: a point in time (UTC), for `created_at`-style columns.
//!
//! ```ignore
//! #[model]
//! pub struct Post {
//!     pub id: i64,
//!     pub created_at: Option<Timestamp>,
//!     pub updated_at: Option<Timestamp>,
//! }
//!
//! let post = Post::find(1).await?;
//! if let Some(t) = post.created_at {
//!     println!("{}", t.format("%d %b %Y"));     // 01 May 2024
//!     println!("{}", t.ago());                   // 3 days ago
//!     assert!(t < Timestamp::now());
//! }
//! ```
//!
//! It is stored and sent as RFC 3339 text (`2024-05-01T10:00:00Z`), and reads
//! the formats every supported database returns.

use crate::value::Value;
use chrono::{DateTime, NaiveDate, NaiveDateTime, SecondsFormat, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::ops::Deref;
use std::str::FromStr;

/// A point in time, in UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(DateTime<Utc>);

impl Timestamp {
    /// The current time.
    pub fn now() -> Self {
        Self(Utc::now())
    }

    /// The time as chrono's `DateTime<Utc>`, for date arithmetic.
    pub fn datetime(&self) -> DateTime<Utc> {
        self.0
    }

    /// Format with [chrono's specifiers](https://docs.rs/chrono/latest/chrono/format/strftime/index.html):
    /// `t.format("%Y-%m-%d %H:%M")`.
    pub fn format(&self, pattern: &str) -> String {
        self.0.format(pattern).to_string()
    }

    /// How long ago, in words: `just now`, `5 minutes ago`, `2 days ago`,
    /// or `in 3 hours` for a time in the future.
    pub fn ago(&self) -> String {
        let secs = (Utc::now() - self.0).num_seconds();
        let (future, secs) = (secs < 0, secs.unsigned_abs());
        if secs < 45 {
            return "just now".into();
        }
        let (n, unit) = match secs {
            s if s < 3_600 => (s.div_ceil(60).max(1), "minute"),
            s if s < 86_400 => (s / 3_600, "hour"),
            s if s < 2_592_000 => (s / 86_400, "day"),
            s if s < 31_536_000 => (s / 2_592_000, "month"),
            s => (s / 31_536_000, "year"),
        };
        let words = format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
        if future {
            format!("in {words}")
        } else {
            format!("{words} ago")
        }
    }
}

impl Deref for Timestamp {
    type Target = DateTime<Utc>;
    fn deref(&self) -> &DateTime<Utc> {
        &self.0
    }
}

impl From<DateTime<Utc>> for Timestamp {
    fn from(v: DateTime<Utc>) -> Self {
        Self(v)
    }
}

impl From<Timestamp> for DateTime<Utc> {
    fn from(v: Timestamp) -> Self {
        v.0
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.to_rfc3339_opts(SecondsFormat::Secs, true))
    }
}

/// The text could not be read as a date and time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimestampError(String);

impl fmt::Display for TimestampError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{}` is not a date and time (expected e.g. 2024-05-01T10:00:00Z)", self.0)
    }
}

impl std::error::Error for TimestampError {}

impl FromStr for Timestamp {
    type Err = TimestampError;

    /// Reads RFC 3339 (`2024-05-01T10:00:00Z`, `...+02:00`), the database forms
    /// `2024-05-01 10:00:00[.123][+00]` (taken as UTC without an offset) and
    /// plain dates (`2024-05-01`, midnight UTC).
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let t = s.trim();
        if let Ok(d) = DateTime::parse_from_rfc3339(t) {
            return Ok(Self(d.with_timezone(&Utc)));
        }
        for f in ["%Y-%m-%d %H:%M:%S%.f%#z", "%Y-%m-%d %H:%M:%S%.f%:z", "%Y-%m-%dT%H:%M:%S%.f%#z"] {
            if let Ok(d) = DateTime::parse_from_str(t, f) {
                return Ok(Self(d.with_timezone(&Utc)));
            }
        }
        for f in ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M"] {
            if let Ok(d) = NaiveDateTime::parse_from_str(t, f) {
                return Ok(Self(d.and_utc()));
            }
        }
        if let Ok(d) = NaiveDate::parse_from_str(t, "%Y-%m-%d") {
            return Ok(Self(d.and_hms_opt(0, 0, 0).unwrap_or_default().and_utc()));
        }
        Err(TimestampError(t.to_string()))
    }
}

impl Serialize for Timestamp {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl serde::de::Visitor<'_> for V {
            type Value = Timestamp;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a date and time like 2024-05-01T10:00:00Z")
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Timestamp, E> {
                v.parse().map_err(E::custom)
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Timestamp, E> {
                DateTime::from_timestamp(v, 0).map(Timestamp).ok_or_else(|| E::custom(format!("{v} is out of range")))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Timestamp, E> {
                self.visit_i64(i64::try_from(v).map_err(E::custom)?)
            }
        }
        d.deserialize_any(V)
    }
}

impl From<Timestamp> for Value {
    fn from(v: Timestamp) -> Self {
        Value::Text(v.to_string())
    }
}

impl chyabrung_core::openapi::ToSchema for Timestamp {
    fn schema(_: &mut chyabrung_core::openapi::Components) -> serde_json::Value {
        serde_json::json!({ "type": "string", "format": "date-time" })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_database_formats() {
        let want: Timestamp = "2024-05-01T10:00:00Z".parse().unwrap();
        for s in [
            "2024-05-01T10:00:00Z",
            "2024-05-01T12:00:00+02:00",
            "2024-05-01 10:00:00",
            "2024-05-01 10:00:00.000",
            "2024-05-01 10:00:00+00",
            "2024-05-01 10:00:00+00:00",
        ] {
            assert_eq!(s.parse::<Timestamp>().unwrap(), want, "{s}");
        }
        assert_eq!("2024-05-01".parse::<Timestamp>().unwrap().format("%H:%M"), "00:00");
        assert!("yesterday".parse::<Timestamp>().is_err());
    }

    #[test]
    fn json_round_trip_and_words() {
        let t: Timestamp = "2024-05-01T10:00:00Z".parse().unwrap();
        let j = serde_json::to_value(t).unwrap();
        assert_eq!(j, "2024-05-01T10:00:00Z");
        assert_eq!(serde_json::from_value::<Timestamp>(j).unwrap(), t);
        assert_eq!(Timestamp::now().ago(), "just now");
        assert_eq!(Timestamp(Utc::now() - chrono::Duration::days(3)).ago(), "3 days ago");
        assert_eq!(Timestamp(Utc::now() - chrono::Duration::minutes(1)).ago(), "1 minute ago");
        assert_eq!(Timestamp(Utc::now() + chrono::Duration::hours(2) + chrono::Duration::seconds(5)).ago(), "in 2 hours");
        assert!(t < Timestamp::now());
    }
}
