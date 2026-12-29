//! Reading dates and saying how long ago they were.

use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};

/// Read RFC 3339 (`2024-05-01T10:00:00Z`, `...+02:00`), the database forms
/// `2024-05-01 10:00:00[.123][+00]` (UTC without an offset) and plain dates
/// (`2024-05-01`, midnight UTC).
pub fn parse(s: &str) -> Option<DateTime<Utc>> {
    let t = s.trim();
    if let Ok(d) = DateTime::parse_from_rfc3339(t) {
        return Some(d.with_timezone(&Utc));
    }
    for f in ["%Y-%m-%d %H:%M:%S%.f%#z", "%Y-%m-%d %H:%M:%S%.f%:z", "%Y-%m-%dT%H:%M:%S%.f%#z"] {
        if let Ok(d) = DateTime::parse_from_str(t, f) {
            return Some(d.with_timezone(&Utc));
        }
    }
    for f in ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M"] {
        if let Ok(d) = NaiveDateTime::parse_from_str(t, f) {
            return Some(d.and_utc());
        }
    }
    let day = NaiveDate::parse_from_str(t, "%Y-%m-%d").ok()?;
    Some(day.and_hms_opt(0, 0, 0)?.and_utc())
}

/// How long ago, in words: `just now`, `5 minutes ago`, `2 days ago`, or
/// `in 3 hours` for a time in the future.
pub fn ago(time: DateTime<Utc>) -> String {
    let secs = (Utc::now() - time).num_seconds();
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
