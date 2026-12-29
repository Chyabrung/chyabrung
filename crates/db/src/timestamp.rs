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
use chrono::{DateTime, SecondsFormat, Utc};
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
        chyabrung_core::date::ago(self.0)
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
        chyabrung_core::date::parse(s).map(Self).ok_or_else(|| TimestampError(s.trim().to_string()))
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
