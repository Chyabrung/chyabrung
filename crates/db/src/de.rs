//! A lenient deserializer from database rows into Rust structs.
//!
//! Databases disagree on types (SQLite booleans are integers, timestamps
//! are text, JSON columns are strings...). This deserializer converts on
//! demand: integers into `bool`, numeric text into numbers, JSON text into
//! nested structs / vectors, and so on.

use crate::value::Value;
use serde::de::{self, DeserializeOwned, DeserializeSeed, IntoDeserializer, MapAccess, Visitor};
use serde::forward_to_deserialize_any;
use std::fmt;
use std::sync::Arc;

/// A row as ordered `(column, value)` pairs. The rows of a result share the
/// names of their columns.
pub type Row = Vec<(Arc<str>, Value)>;

/// Error converting a row into a Rust type.
#[derive(Debug)]
pub struct RowError(pub String);

impl fmt::Display for RowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for RowError {}
impl de::Error for RowError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        RowError(msg.to_string())
    }
}

/// Deserialize a row into `T`.
///
/// If `T` is a single primitive (e.g. `i64` for `COUNT(*)`), the first column is used.
pub fn from_row<T: DeserializeOwned>(row: Row) -> Result<T, RowError> {
    T::deserialize(RowDeserializer { row })
}

/// Convert a row to a JSON object.
pub fn row_to_json(row: &Row) -> serde_json::Map<String, serde_json::Value> {
    row.iter().map(|(k, v)| (k.to_string(), v.to_json())).collect()
}

struct RowDeserializer {
    row: Row,
}

impl RowDeserializer {
    fn first(self) -> Result<ValueDe, RowError> {
        self.row
            .into_iter()
            .next()
            .map(|(_, v)| ValueDe(v))
            .ok_or_else(|| RowError("row has no columns".into()))
    }
}

macro_rules! via_first {
    ($($m:ident),*) => {
        $(fn $m<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
            self.first()?.$m(visitor)
        })*
    };
}

impl<'de> de::Deserializer<'de> for RowDeserializer {
    type Error = RowError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.deserialize_map(visitor)
    }
    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_map(RowMap { iter: self.row.into_iter(), value: None })
    }
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.deserialize_map(visitor)
    }
    fn deserialize_tuple<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, Self::Error> {
        let values: Vec<ValueDe> = self.row.into_iter().map(|(_, v)| ValueDe(v)).collect();
        visitor.visit_seq(de::value::SeqDeserializer::new(values.into_iter()))
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_newtype_struct(self)
    }
    via_first!(
        deserialize_bool, deserialize_i8, deserialize_i16, deserialize_i32, deserialize_i64, deserialize_u8,
        deserialize_u16, deserialize_u32, deserialize_u64, deserialize_f32, deserialize_f64, deserialize_char,
        deserialize_str, deserialize_string, deserialize_option, deserialize_bytes, deserialize_byte_buf,
        deserialize_seq
    );
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.first()?.deserialize_enum(name, variants, visitor)
    }
    forward_to_deserialize_any! { unit unit_struct tuple_struct identifier ignored_any i128 u128 }
}

struct RowMap {
    iter: std::vec::IntoIter<(Arc<str>, Value)>,
    value: Option<Value>,
}

impl<'de> MapAccess<'de> for RowMap {
    type Error = RowError;
    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, Self::Error> {
        match self.iter.next() {
            Some((k, v)) => {
                self.value = Some(v);
                seed.deserialize((&*k).into_deserializer()).map(Some)
            }
            None => Ok(None),
        }
    }
    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Self::Error> {
        let v = self.value.take().unwrap_or(Value::Null);
        seed.deserialize(ValueDe(v))
    }
}

/// Deserializer for a single value.
pub struct ValueDe(pub Value);

impl<'de> IntoDeserializer<'de, RowError> for ValueDe {
    type Deserializer = ValueDe;
    fn into_deserializer(self) -> Self::Deserializer {
        self
    }
}

impl ValueDe {
    fn as_i64(&self) -> Result<i64, RowError> {
        match &self.0 {
            Value::Int(i) => Ok(*i),
            Value::Bool(b) => Ok(*b as i64),
            Value::Float(f) if f.fract() == 0.0 => Ok(*f as i64),
            Value::Text(s) => s.trim().parse().map_err(|_| RowError(format!("cannot convert `{s}` to an integer"))),
            Value::Json(j) if is_scalar(j) => ValueDe(Value::from_json(j.clone())).as_i64(),
            other => Err(RowError(format!("expected an integer, found {other}"))),
        }
    }
    fn as_f64(&self) -> Result<f64, RowError> {
        match &self.0 {
            Value::Int(i) => Ok(*i as f64),
            Value::Float(f) => Ok(*f),
            Value::Text(s) => s.trim().parse().map_err(|_| RowError(format!("cannot convert `{s}` to a number"))),
            Value::Json(j) if is_scalar(j) => ValueDe(Value::from_json(j.clone())).as_f64(),
            other => Err(RowError(format!("expected a number, found {other}"))),
        }
    }
    fn json(self) -> Result<serde_json::Value, Value> {
        match self.0 {
            Value::Json(j) => Ok(j),
            Value::Text(s) => serde_json::from_str(&s).map_err(|_| Value::Text(s)),
            other => Err(other),
        }
    }
}

/// A number, a text or a yes/no, and not `null`.
fn is_scalar(j: &serde_json::Value) -> bool {
    j.is_number() || j.is_string() || j.is_boolean()
}

macro_rules! int_method {
    ($($m:ident => $visit:ident : $t:ty),*) => {
        $(fn $m<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
            let i = self.as_i64()?;
            let v = <$t>::try_from(i).map_err(|_| RowError(format!("{i} is out of range for {}", stringify!($t))))?;
            visitor.$visit(v)
        })*
    };
}

impl<'de> de::Deserializer<'de> for ValueDe {
    type Error = RowError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match self.0 {
            Value::Null => visitor.visit_unit(),
            Value::Bool(b) => visitor.visit_bool(b),
            Value::Int(i) => visitor.visit_i64(i),
            Value::Float(f) => visitor.visit_f64(f),
            // Text stays text, also when a visitor typed `[]`.
            Value::Text(s) => visitor.visit_string(s),
            Value::Json(j) => j.deserialize_any(visitor).map_err(|e| RowError(e.to_string())),
            Value::Bytes(b) => visitor.visit_byte_buf(b),
        }
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        let b = match &self.0 {
            Value::Bool(b) => *b,
            Value::Int(i) => *i != 0,
            Value::Float(f) => *f != 0.0,
            Value::Text(s) => matches!(s.to_ascii_lowercase().as_str(), "1" | "true" | "t" | "yes" | "y"),
            Value::Json(j) if is_scalar(j) => return ValueDe(Value::from_json(j.clone())).deserialize_bool(visitor),
            other => return Err(RowError(format!("expected a boolean, found {other}"))),
        };
        visitor.visit_bool(b)
    }

    int_method!(
        deserialize_i8 => visit_i8: i8, deserialize_i16 => visit_i16: i16, deserialize_i32 => visit_i32: i32,
        deserialize_i64 => visit_i64: i64, deserialize_u8 => visit_u8: u8, deserialize_u16 => visit_u16: u16,
        deserialize_u32 => visit_u32: u32
    );

    fn deserialize_u64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        // Numbers above `i64::MAX` come as text.
        if let Some(n) = self.0.as_text().and_then(|s| s.trim().parse().ok()) {
            return visitor.visit_u64(n);
        }
        let i = self.as_i64()?;
        visitor.visit_u64(u64::try_from(i).map_err(|_| RowError(format!("{i} is out of range for u64")))?)
    }

    fn deserialize_f32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_f32(self.as_f64()? as f32)
    }
    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_f64(self.as_f64()?)
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.deserialize_string(visitor)
    }
    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match self.0 {
            Value::Text(s) => visitor.visit_string(s),
            Value::Bytes(b) => visitor.visit_string(String::from_utf8_lossy(&b).into_owned()),
            Value::Null => Err(RowError("expected a string, found NULL (use Option<String>)".into())),
            other => visitor.visit_string(other.key()),
        }
    }
    fn deserialize_char<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match &self.0 {
            Value::Text(s) if s.chars().count() == 1 => visitor.visit_char(s.chars().next().unwrap_or_default()),
            other => Err(RowError(format!("expected a single character, found {other}"))),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        if matches!(self.0, Value::Null | Value::Json(serde_json::Value::Null)) {
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        if let Value::Bytes(b) = self.0 {
            return visitor.visit_seq(de::value::SeqDeserializer::new(b.into_iter()));
        }
        match self.json() {
            Ok(j) => j.deserialize_seq(visitor).map_err(|e| RowError(e.to_string())),
            Err(other) => Err(RowError(format!("expected a JSON array, found {other}"))),
        }
    }
    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match self.json() {
            Ok(j) => j.deserialize_map(visitor).map_err(|e| RowError(e.to_string())),
            Err(other) => Err(RowError(format!("expected a JSON object, found {other}"))),
        }
    }
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        match self.json() {
            Ok(j) => j.deserialize_struct(name, fields, visitor).map_err(|e| RowError(e.to_string())),
            Err(other) => Err(RowError(format!("expected a JSON object for `{name}`, found {other}"))),
        }
    }
    fn deserialize_tuple<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, Self::Error> {
        self.deserialize_seq(visitor)
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_newtype_struct(self)
    }
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        match self.0 {
            Value::Text(s) => visitor.visit_enum(s.into_deserializer()),
            Value::Json(j) => j.deserialize_enum(name, variants, visitor).map_err(|e| RowError(e.to_string())),
            other => Err(RowError(format!("expected an enum variant name, found {other}"))),
        }
    }
    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match self.0 {
            Value::Bytes(b) => visitor.visit_byte_buf(b),
            Value::Text(s) => visitor.visit_byte_buf(s.into_bytes()),
            other => Err(RowError(format!("expected bytes, found {other}"))),
        }
    }
    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.deserialize_bytes(visitor)
    }
    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_unit()
    }
    forward_to_deserialize_any! { unit_struct tuple_struct identifier ignored_any i128 u128 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize, Debug, PartialEq)]
    struct U {
        id: i64,
        active: bool,
        score: f32,
        name: String,
        bio: Option<String>,
        tags: Vec<String>,
        meta: Meta,
    }
    #[derive(Deserialize, Debug, PartialEq)]
    struct Meta {
        a: u8,
    }

    #[test]
    fn lenient_row() {
        let row: Row = vec![
            ("id".into(), Value::Int(1)),
            ("active".into(), Value::Int(1)),
            ("score".into(), Value::Text("2.5".into())),
            ("name".into(), Value::Text("Ann".into())),
            ("bio".into(), Value::Null),
            ("tags".into(), Value::Text(r#"["a","b"]"#.into())),
            ("meta".into(), Value::Text(r#"{"a":3}"#.into())),
        ];
        let u: U = from_row(row).unwrap();
        assert_eq!(
            u,
            U { id: 1, active: true, score: 2.5, name: "Ann".into(), bio: None, tags: vec!["a".into(), "b".into()], meta: Meta { a: 3 } }
        );
    }

    #[test]
    fn scalar_from_first_column() {
        let n: i64 = from_row(vec![("aggregate".into(), Value::Int(7))]).unwrap();
        assert_eq!(n, 7);
    }

    #[test]
    fn json_value_target() {
        let v: serde_json::Value = from_row(vec![("x".into(), Value::Int(1))]).unwrap();
        assert_eq!(v, serde_json::json!({"x": 1}));
    }
}
