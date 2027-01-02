//! The [`Path`] extractor and a small serde deserializer for path params.

use super::FromRequestParts;
use crate::error::{Error, Result};
use crate::request::PathParams;
use http::request::Parts;
use serde::de::{self, DeserializeOwned, DeserializeSeed, IntoDeserializer, MapAccess, SeqAccess, Visitor};
use serde::forward_to_deserialize_any;
use std::fmt;

/// Extract typed path parameters.
///
/// - a single value: `Path(id): Path<i64>` for `/users/{id}`
/// - a tuple: `Path((user, post)): Path<(i64, String)>`
/// - a struct with fields named after the params
/// - an `Option` for an optional parameter: `Path(page): Path<Option<u32>>`
///   for `/posts/{page?}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Path<T>(pub T);

impl<T> std::ops::Deref for Path<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: DeserializeOwned + Send> FromRequestParts for Path<T> {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        let empty = PathParams::default();
        let params = parts.extensions.get::<PathParams>().unwrap_or(&empty);
        T::deserialize(ParamsDeserializer { params: &params.0 })
            .map(Path)
            .map_err(|e| Error::bad_request(format!("Invalid path parameter: {}", e.0)))
    }
}

/// Deserialize path params into `T` (exposed for other crates).
pub fn deserialize_params<T: DeserializeOwned>(params: &[(String, String)]) -> Result<T> {
    T::deserialize(ParamsDeserializer { params })
        .map_err(|e| Error::bad_request(format!("Invalid path parameter: {}", e.0)))
}

/// Error from the path deserializer.
#[derive(Debug)]
pub struct PathDeError(String);

impl fmt::Display for PathDeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for PathDeError {}
impl de::Error for PathDeError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        PathDeError(msg.to_string())
    }
}

struct ParamsDeserializer<'a> {
    params: &'a [(String, String)],
}

impl<'a> ParamsDeserializer<'a> {
    fn single(&self) -> Result<ValueDeserializer<'a>, PathDeError> {
        match self.params {
            [(_, v)] => Ok(ValueDeserializer(v)),
            other => Err(PathDeError(format!(
                "expected 1 path parameter but the route has {}",
                other.len()
            ))),
        }
    }
}

macro_rules! single_value {
    ($($m:ident),*) => {
        $(fn $m<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
            self.single()?.$m(visitor)
        })*
    };
}

impl<'de, 'a> de::Deserializer<'de> for ParamsDeserializer<'a> {
    type Error = PathDeError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        if self.params.len() == 1 {
            self.single()?.deserialize_any(visitor)
        } else {
            self.deserialize_map(visitor)
        }
    }

    single_value!(
        deserialize_bool, deserialize_i8, deserialize_i16, deserialize_i32, deserialize_i64,
        deserialize_u8, deserialize_u16, deserialize_u32, deserialize_u64, deserialize_f32,
        deserialize_f64, deserialize_char, deserialize_str, deserialize_string,
        deserialize_bytes, deserialize_byte_buf, deserialize_identifier
    );

    /// An optional parameter that was left out is `None`.
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        if self.params.is_empty() {
            return visitor.visit_none();
        }
        self.single()?.deserialize_option(visitor)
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
        self.single()?.deserialize_enum(name, variants, visitor)
    }

    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_unit()
    }
    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_unit()
    }
    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_unit()
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_seq(ParamSeq { iter: self.params.iter(), missing: 0, len: self.params.len() })
    }
    fn deserialize_tuple<V: Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value, Self::Error> {
        if len < self.params.len() {
            return Err(PathDeError(format!(
                "expected a tuple of {len} path parameters but the route has {}",
                self.params.len()
            )));
        }
        visitor.visit_seq(ParamSeq { iter: self.params.iter(), missing: len - self.params.len(), len })
    }
    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        len: usize,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.deserialize_tuple(len, visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_map(ParamMap { iter: self.params.iter(), value: None })
    }
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.deserialize_map(visitor)
    }
}

struct ParamSeq<'a> {
    iter: std::slice::Iter<'a, (String, String)>,
    /// How many values of a tuple the address does not have.
    missing: usize,
    len: usize,
}

/// A value the address does not have: `None` for an `Option`, else an error.
struct MissingValue {
    wanted: usize,
    given: usize,
}

impl<'de> de::Deserializer<'de> for MissingValue {
    type Error = PathDeError;

    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
        Err(PathDeError(format!("expected a tuple of {} path parameters but the route has {}", self.wanted, self.given)))
    }
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_none()
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf unit
        unit_struct newtype_struct seq tuple tuple_struct map struct enum identifier ignored_any
    }
}

impl<'de, 'a> SeqAccess<'de> for ParamSeq<'a> {
    type Error = PathDeError;
    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>, Self::Error> {
        match self.iter.next() {
            Some((_, v)) => seed.deserialize(ValueDeserializer(v)).map(Some),
            None if self.missing > 0 => {
                let value = MissingValue { wanted: self.len, given: self.len - self.missing };
                self.missing -= 1;
                seed.deserialize(value).map(Some)
            }
            None => Ok(None),
        }
    }
}

struct ParamMap<'a> {
    iter: std::slice::Iter<'a, (String, String)>,
    value: Option<&'a str>,
}

impl<'de, 'a> MapAccess<'de> for ParamMap<'a> {
    type Error = PathDeError;
    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, Self::Error> {
        match self.iter.next() {
            Some((k, v)) => {
                self.value = Some(v);
                seed.deserialize(ValueDeserializer(k)).map(Some)
            }
            None => Ok(None),
        }
    }
    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Self::Error> {
        let v = self.value.take().ok_or_else(|| PathDeError("value without key".into()))?;
        seed.deserialize(ValueDeserializer(v))
    }
}

/// Deserializes a single string value, parsing primitives on demand.
struct ValueDeserializer<'a>(&'a str);

macro_rules! parse_value {
    ($($m:ident => $visit:ident : $t:ty),* $(,)?) => {
        $(fn $m<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
            let v: $t = self.0.parse().map_err(|_| {
                PathDeError(format!("cannot parse `{}` as {}", self.0, stringify!($t)))
            })?;
            visitor.$visit(v)
        })*
    };
}

impl<'de, 'a> de::Deserializer<'de> for ValueDeserializer<'a> {
    type Error = PathDeError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_str(self.0)
    }

    parse_value!(
        deserialize_bool => visit_bool: bool,
        deserialize_i8 => visit_i8: i8,
        deserialize_i16 => visit_i16: i16,
        deserialize_i32 => visit_i32: i32,
        deserialize_i64 => visit_i64: i64,
        deserialize_u8 => visit_u8: u8,
        deserialize_u16 => visit_u16: u16,
        deserialize_u32 => visit_u32: u32,
        deserialize_u64 => visit_u64: u64,
        deserialize_f32 => visit_f32: f32,
        deserialize_f64 => visit_f64: f64,
        deserialize_char => visit_char: char,
    );

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_some(self)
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
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_enum(IntoDeserializer::<PathDeError>::into_deserializer(self.0))
    }

    forward_to_deserialize_any! {
        str string bytes byte_buf unit unit_struct seq tuple tuple_struct map struct
        identifier ignored_any i128 u128
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    fn p(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn single_int() {
        let v: i64 = deserialize_params(&p(&[("id", "42")])).ok().unwrap_or_default();
        assert_eq!(v, 42);
    }

    #[test]
    fn single_string() {
        let v: String = deserialize_params(&p(&[("slug", "hello-world")])).ok().unwrap_or_default();
        assert_eq!(v, "hello-world");
    }

    #[test]
    fn tuple() {
        let v: Option<(i64, String)> = deserialize_params(&p(&[("a", "1"), ("b", "x")])).ok();
        assert_eq!(v, Some((1, "x".to_string())));
    }

    #[test]
    fn optional_values() {
        assert_eq!(deserialize_params::<Option<u32>>(&[]).ok(), Some(None));
        assert_eq!(deserialize_params::<Option<u32>>(&p(&[("page", "2")])).ok(), Some(Some(2)));
        assert!(deserialize_params::<Option<u32>>(&p(&[("page", "x")])).is_err());
        assert!(deserialize_params::<u32>(&[]).is_err());
        type Date = (i32, Option<u32>, Option<u32>);
        assert_eq!(deserialize_params::<Date>(&p(&[("y", "2027"), ("m", "1")])).ok(), Some((2027, Some(1), None)));
        let e = deserialize_params::<(i32, u32)>(&p(&[("y", "2027")])).unwrap_err();
        assert!(e.message().contains("tuple of 2 path parameters but the route has 1"), "{}", e.message());
    }

    #[test]
    fn strukt() {
        #[derive(Deserialize, PartialEq, Debug)]
        struct P {
            user: u32,
            post: String,
        }
        let v: Option<P> = deserialize_params(&p(&[("user", "7"), ("post", "abc")])).ok();
        assert_eq!(v, Some(P { user: 7, post: "abc".into() }));
    }

    #[test]
    fn bad_int_is_error() {
        let r: Result<i64> = deserialize_params(&p(&[("id", "abc")]));
        assert!(r.is_err());
    }

    #[test]
    fn unit_enum() {
        #[derive(Deserialize, PartialEq, Debug)]
        #[serde(rename_all = "lowercase")]
        enum Kind {
            Admin,
            User,
        }
        let v: Option<Kind> = deserialize_params(&p(&[("kind", "admin")])).ok();
        assert_eq!(v, Some(Kind::Admin));
    }
}
