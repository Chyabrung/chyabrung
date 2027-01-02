//! PostgreSQL's own binary format, for the types SQLx has no Rust type for,
//! and for arrays and dates that don't fit in one (`NULL`s, `infinity`).

use serde_json::Value as Json;
use sqlx::postgres::{PgTypeInfo, PgTypeKind};
use sqlx::TypeInfo;

const DAY: i64 = 86_400_000_000;

/// One value, in a form PostgreSQL reads back. `None` for an unknown type.
pub(crate) fn decode(ty: &PgTypeInfo, raw: &[u8]) -> Option<Json> {
    match ty.kind() {
        PgTypeKind::Array(element) => return array(element, raw),
        PgTypeKind::Domain(inner) => return decode(inner, raw),
        PgTypeKind::Enum(_) => return text(raw),
        PgTypeKind::Simple => {}
        _ => return None,
    }
    Some(match ty.name().to_ascii_uppercase().as_str() {
        "TEXT" | "VARCHAR" | "CHAR" | "\"CHAR\"" | "BPCHAR" | "NAME" | "CITEXT" | "XML" | "UNKNOWN" => return text(raw),
        "BOOL" => (*raw.first()? != 0).into(),
        "INT2" => i16::from_be_bytes(raw.try_into().ok()?).into(),
        "INT4" => i32::from_be_bytes(raw.try_into().ok()?).into(),
        "INT8" => i64::from_be_bytes(raw.try_into().ok()?).into(),
        "OID" => u32::from_be_bytes(raw.try_into().ok()?).into(),
        // Through its text, or 0.1 becomes 0.10000000149011612.
        "FLOAT4" => float(f32::from_be_bytes(raw.try_into().ok()?).to_string().parse().ok()?),
        "FLOAT8" => float(f64::from_be_bytes(raw.try_into().ok()?)),
        "NUMERIC" => crate::db::numeric_digits(raw)?.into(),
        "BYTEA" => format!("\\x{}", hex::encode(raw)).into(),
        "UUID" => sqlx::types::Uuid::from_slice(raw).ok()?.to_string().into(),
        "JSON" => serde_json::from_slice(raw).ok()?,
        "JSONB" => serde_json::from_slice(raw.get(1..)?).ok()?,
        "DATE" => date(i32::from_be_bytes(raw.try_into().ok()?)).into(),
        "TIMESTAMP" => moment(i64::from_be_bytes(raw.try_into().ok()?), "").into(),
        "TIMESTAMPTZ" => moment(i64::from_be_bytes(raw.try_into().ok()?), "Z").into(),
        "TIME" => time(i64::from_be_bytes(raw.try_into().ok()?)).into(),
        "TIMETZ" => {
            let (at, zone) = (Reader(raw).i64()?, i32::from_be_bytes(raw.get(8..12)?.try_into().ok()?));
            // Counted to the west, in seconds.
            let (sign, zone) = (if zone > 0 { '-' } else { '+' }, zone.unsigned_abs());
            let seconds = if zone % 60 == 0 { String::new() } else { format!(":{:02}", zone % 60) };
            format!("{}{sign}{:02}:{:02}{seconds}", time(at), zone / 3600, zone / 60 % 60).into()
        }
        "INTERVAL" => interval(raw)?.into(),
        "INET" | "CIDR" => address(raw)?.into(),
        "MACADDR" | "MACADDR8" => raw.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":").into(),
        "BIT" | "VARBIT" => {
            let bits = usize::try_from(Reader(raw).i32()?).ok()?;
            let all: String = raw.get(4..)?.iter().map(|b| format!("{b:08b}")).collect();
            all.get(..bits)?.into()
        }
        _ => return None,
    })
}

fn text(raw: &[u8]) -> Option<Json> {
    std::str::from_utf8(raw).ok().map(Json::from)
}

fn float(f: f64) -> Json {
    serde_json::Number::from_f64(f).map(Json::Number).unwrap_or_else(|| f.to_string().into())
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }
    fn i32(&mut self) -> Option<i32> {
        self.take(4)?.try_into().ok().map(i32::from_be_bytes)
    }
    fn i64(&mut self) -> Option<i64> {
        self.take(8)?.try_into().ok().map(i64::from_be_bytes)
    }
}

fn array(element: &PgTypeInfo, raw: &[u8]) -> Option<Json> {
    let mut r = Reader(raw);
    let (dimensions, _nulls, _oid) = (r.i32()?, r.i32()?, r.i32()?);
    let mut sizes = Vec::new();
    for _ in 0..dimensions {
        let (size, _first) = (r.i32()?, r.i32()?);
        sizes.push(size);
    }
    if sizes.is_empty() {
        return Some(Json::Array(Vec::new()));
    }
    rows(element, &mut r, &sizes)
}

fn rows(element: &PgTypeInfo, r: &mut Reader<'_>, sizes: &[i32]) -> Option<Json> {
    let Some((size, inner)) = sizes.split_first() else {
        return match r.i32()? {
            -1 => Some(Json::Null),
            length => decode(element, r.take(usize::try_from(length).ok()?)?),
        };
    };
    (0..*size).map(|_| rows(element, r, inner)).collect::<Option<Vec<_>>>().map(Json::Array)
}

/// Year (0 is 1 BC), month and day, from the days since 2000-01-01.
fn calendar(days: i64) -> (i64, i64, i64) {
    // Counted from 0000-03-01, so that a leap day is the last of its year.
    let days = days + 730_425;
    let (era, day) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let of_year = day - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let (d, m) = (of_year - (153 * month + 2) / 5 + 1, if month < 10 { month + 3 } else { month - 9 });
    (year + era * 400 + i64::from(m <= 2), m, d)
}

/// The day, and what follows it in the years before Christ.
fn day(days: i64) -> (String, &'static str) {
    let (y, m, d) = calendar(days);
    let (y, era) = if y > 0 { (y, "") } else { (1 - y, " BC") };
    (format!("{y:04}-{m:02}-{d:02}"), era)
}

fn date(days: i32) -> String {
    match days {
        i32::MAX => "infinity".into(),
        i32::MIN => "-infinity".into(),
        days => {
            let (day, era) = day(days.into());
            day + era
        }
    }
}

fn moment(micros: i64, zone: &str) -> String {
    match micros {
        i64::MAX => "infinity".into(),
        i64::MIN => "-infinity".into(),
        micros => {
            let (day, era) = day(micros.div_euclid(DAY));
            format!("{day}T{}{zone}{era}", time(micros.rem_euclid(DAY)))
        }
    }
}

/// `08:30:00`, with 3 or 6 decimals when there are any.
fn time(micros: i64) -> String {
    let (seconds, part) = (micros / 1_000_000, micros % 1_000_000);
    let whole = format!("{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60);
    match part {
        0 => whole,
        n if n % 1000 == 0 => format!("{whole}.{:03}", n / 1000),
        n => format!("{whole}.{n:06}"),
    }
}

/// As PostgreSQL writes it: `1 year 2 mons 3 days 04:05:06`.
fn interval(raw: &[u8]) -> Option<String> {
    let mut r = Reader(raw);
    let (micros, days, months) = (r.i64()?, r.i32()?, r.i32()?);
    match (micros, days, months) {
        (i64::MAX, i32::MAX, i32::MAX) => return Some("infinity".into()),
        (i64::MIN, i32::MIN, i32::MIN) => return Some("-infinity".into()),
        _ => {}
    }
    let mut parts: Vec<String> = [(months / 12, "years"), (months % 12, "mons"), (days, "days")]
        .iter()
        .filter(|(n, _)| *n != 0)
        .map(|(n, unit)| format!("{n} {}", if *n == 1 { unit.trim_end_matches('s') } else { unit }))
        .collect();
    if micros != 0 || parts.is_empty() {
        let micros_text = time(i64::try_from(micros.unsigned_abs()).ok()?);
        // A sign of its own: after `-1 days`, a plain time would still be positive.
        parts.push(if micros < 0 { format!("-{micros_text}") } else { micros_text });
    }
    Some(parts.join(" "))
}

fn address(raw: &[u8]) -> Option<String> {
    let (&[_, bits, cidr, _], ip) = raw.split_first_chunk::<4>()?;
    let (ip, all) = match ip.len() {
        4 => (std::net::IpAddr::from(<[u8; 4]>::try_from(ip).ok()?), 32),
        16 => (std::net::IpAddr::from(<[u8; 16]>::try_from(ip).ok()?), 128),
        _ => return None,
    };
    Some(if cidr == 0 && bits == all { ip.to_string() } else { format!("{ip}/{bits}") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_before_and_after_every_calendar_edge() {
        for (days, want) in [(0, "2000-01-01"), (59, "2000-02-29"), (60, "2000-03-01"), (-1, "1999-12-31"), (-730_119, "0001-01-01"), (-730_120, "0001-12-31 BC"), (6_574_364, "19999-12-31"), (i32::MAX, "infinity")] {
            assert_eq!(date(days), want, "{days}");
        }
        assert_eq!(moment(-1, "Z"), "1999-12-31T23:59:59.999999Z");
        assert_eq!(moment(500_000, ""), "2000-01-01T00:00:00.500");
    }
}
