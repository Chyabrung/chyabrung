use crate::openapi::{Components, ToSchema};
use rand::RngCore;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A unique id that sorts by the time it was made, made by
/// [`ulid()`](super::ulid): `01K7XRWX0E4CMFRGZ8F5T0XFJN`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ulid(u128);

impl Ulid {
    pub(super) fn new() -> Self {
        let mut bytes = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut bytes[6..]);
        let ms = u128::try_from(crate::clock::now_ms()).unwrap_or(0) & ((1 << 48) - 1);
        Self((ms << 80) | u128::from_be_bytes(bytes))
    }
}

impl fmt::Display for Ulid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text: String = (0..26).rev().map(|i| char::from(ALPHABET[(self.0 >> (i * 5)) as usize & 31])).collect();
        f.pad(&text)
    }
}
impl fmt::Debug for Ulid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// The text is not a ULID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UlidError(String);

impl fmt::Display for UlidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{}` is not a ULID (expected 26 letters and digits like 01K7XRWX0E4CMFRGZ8F5T0XFJN)", self.0)
    }
}
impl std::error::Error for UlidError {}

impl FromStr for Ulid {
    type Err = UlidError;

    /// Reads upper and lower case.
    fn from_str(s: &str) -> Result<Self, UlidError> {
        let digit = |b: u8| ALPHABET.iter().position(|a| *a == b.to_ascii_uppercase()).map(|d| d as u128);
        // 26 characters hold 130 bits, so the first one is at most 7.
        Some(s)
            .filter(|s| s.len() == 26 && s.as_bytes()[0] <= b'7')
            .and_then(|s| s.bytes().try_fold(0u128, |n, b| Some((n << 5) | digit(b)?)))
            .map(Self)
            .ok_or_else(|| UlidError(s.to_string()))
    }
}

impl Serialize for Ulid {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}
impl<'de> Deserialize<'de> for Ulid {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?.parse().map_err(serde::de::Error::custom)
    }
}

impl ToSchema for Ulid {
    fn schema(_: &mut Components) -> serde_json::Value {
        serde_json::json!({ "type": "string", "minLength": 26, "maxLength": 26 })
    }
}
