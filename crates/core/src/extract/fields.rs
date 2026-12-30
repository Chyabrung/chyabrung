//! Reads what forms and query strings send, which is always text, into typed
//! structs. One reader for all of them, so they behave the same:
//!
//! - a ticked checkbox (`on`) is `true`, one that isn't ticked is `false`;
//! - a field left blank is `None` for an `Option`;
//! - a field sent more than once, or named `tags[]`, fills a `Vec`;
//! - a value of the wrong type is an error of its field.

use super::upload::{self, UploadedFile};
use crate::error::Error;
use crate::validation::{rules, ValidationErrors};
use serde::de::value::{MapDeserializer, SeqDeserializer, StringDeserializer};
use serde::de::{DeserializeOwned, DeserializeSeed, Deserializer, IntoDeserializer, MapAccess, Visitor};
use serde::forward_to_deserialize_any;
use std::fmt;

/// What one input of a form sent.
#[derive(Debug, Clone)]
pub(crate) enum Part {
    Text(String),
    File(UploadedFile),
}

/// Why a form doesn't fit its type.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FieldError {
    /// Empty until the reader of the struct fills it in.
    field: String,
    /// The key of the message: `validation.<rule>`.
    rule: &'static str,
    /// What the message names besides the field.
    values: Vec<(&'static str, String)>,
    /// For the developer, when no field is to blame.
    detail: String,
}

impl FieldError {
    fn new(rule: &'static str, detail: impl Into<String>) -> Self {
        Self { field: String::new(), rule, values: Vec::new(), detail: detail.into() }
    }

    /// As the error of a form: `label` names a field in the message.
    pub(crate) fn into_invalid(self, label: impl Fn(&str) -> Option<&'static str>) -> Error {
        if self.field.is_empty() {
            return Error::unprocessable(format!("Invalid form data: {}", self.detail));
        }
        let name = label(&self.field).map_or_else(|| self.field.replace('_', " "), str::to_owned);
        let values: Vec<_> = self.values.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let mut errors = ValidationErrors::new();
        errors.add(self.field.clone(), rules::message(self.rule, &self.field, &name, &values));
        errors.into()
    }
}

impl fmt::Display for FieldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.field.is_empty() {
            f.write_str(&self.detail)
        } else {
            write!(f, "`{}`: {}", self.field, self.detail)
        }
    }
}
impl std::error::Error for FieldError {}

impl serde::de::Error for FieldError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        let detail = msg.to_string();
        // The errors of `Timestamp`, `ZonedDateTime`, `Date` and `BsDate`.
        let rule = match () {
            _ if detail.contains("is not a date and time (") => "datetime",
            _ if detail.contains("is not a date (") || detail.contains("is not a BS date (") => "date",
            _ => "invalid",
        };
        Self::new(rule, detail)
    }
    fn missing_field(field: &'static str) -> Self {
        Self { field: field.into(), ..Self::new("required", "missing") }
    }
    fn unknown_variant(variant: &str, expected: &'static [&'static str]) -> Self {
        let list = expected.join(", ");
        Self { values: vec![("values", list.clone())], ..Self::new("one_of", format!("`{variant}` is not one of: {list}")) }
    }
}

/// Everything sent under one name; nothing for an input that sent nothing.
#[derive(Debug, Clone)]
struct Value(Vec<Part>);

impl Value {
    fn is_blank(&self) -> bool {
        self.0.iter().all(|p| matches!(p, Part::Text(t) if t.trim().is_empty()))
    }

    /// The text, the last one when there are several.
    fn text(mut self) -> Result<String, FieldError> {
        match self.0.pop() {
            Some(Part::Text(t)) => Ok(t),
            Some(Part::File(_)) => Err(FieldError::new("invalid", "expected a text, got a file")),
            None => Err(FieldError::new("required", "missing")),
        }
    }
}

macro_rules! whole_numbers {
    ($($method:ident => $visit:ident: $t:ty),*) => {$(
        fn $method<V: Visitor<'de>>(self, v: V) -> Result<V::Value, FieldError> {
            let text = self.text()?;
            let digits = text.trim();
            match digits.parse::<$t>() {
                Ok(n) => v.$visit(n),
                Err(e) => {
                    let mut error = FieldError::new("integer", format!("invalid value `{text}`: {e}"));
                    let unsigned = digits.strip_prefix(['-', '+']).unwrap_or(digits);
                    if !unsigned.is_empty() && unsigned.bytes().all(|b| b.is_ascii_digit()) {
                        error.rule = "integer_between";
                        error.values = vec![("min", <$t>::MIN.to_string()), ("max", <$t>::MAX.to_string())];
                    }
                    Err(error)
                }
            }
        }
    )*};
}

macro_rules! numbers {
    ($($method:ident => $visit:ident: $t:ty),*) => {$(
        fn $method<V: Visitor<'de>>(self, v: V) -> Result<V::Value, FieldError> {
            let text = self.text()?;
            match text.trim().parse::<$t>() {
                Ok(n) if n.is_finite() => v.$visit(n),
                _ => Err(FieldError::new("number", format!("`{text}` is not a number"))),
            }
        }
    )*};
}

impl<'de> Deserializer<'de> for Value {
    type Error = FieldError;

    fn deserialize_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value, FieldError> {
        v.visit_string(self.text()?)
    }
    fn deserialize_bool<V: Visitor<'de>>(self, v: V) -> Result<V::Value, FieldError> {
        if self.is_blank() {
            return v.visit_bool(false);
        }
        let text = self.text()?;
        match text.trim().to_ascii_lowercase().as_str() {
            yes if rules::YES.contains(&yes) => v.visit_bool(true),
            no if rules::NO.contains(&no) => v.visit_bool(false),
            _ => Err(FieldError::new("boolean", format!("`{text}` is not `true` or `false`"))),
        }
    }
    fn deserialize_option<V: Visitor<'de>>(self, v: V) -> Result<V::Value, FieldError> {
        if self.is_blank() {
            v.visit_none()
        } else {
            v.visit_some(self)
        }
    }
    fn deserialize_seq<V: Visitor<'de>>(self, v: V) -> Result<V::Value, FieldError> {
        v.visit_seq(SeqDeserializer::new(self.0.into_iter().map(|p| Value(vec![p]))))
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(mut self, name: &'static str, v: V) -> Result<V::Value, FieldError> {
        if name != upload::FILE {
            return v.visit_newtype_struct(self);
        }
        match self.0.pop() {
            Some(Part::File(file)) => upload::hand_over(file, v),
            Some(Part::Text(_)) => Err(FieldError::new("file", "expected a file, got a text (send the form as `multipart/form-data`)")),
            None => Err(FieldError::new("required", "missing")),
        }
    }
    fn deserialize_enum<V: Visitor<'de>>(self, name: &'static str, variants: &'static [&'static str], v: V) -> Result<V::Value, FieldError> {
        let de: StringDeserializer<FieldError> = self.text()?.into_deserializer();
        de.deserialize_enum(name, variants, v)
    }
    fn deserialize_ignored_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value, FieldError> {
        v.visit_unit()
    }
    whole_numbers! {
        deserialize_i8 => visit_i8: i8, deserialize_i16 => visit_i16: i16, deserialize_i32 => visit_i32: i32, deserialize_i64 => visit_i64: i64,
        deserialize_i128 => visit_i128: i128, deserialize_u8 => visit_u8: u8, deserialize_u16 => visit_u16: u16,
        deserialize_u32 => visit_u32: u32, deserialize_u64 => visit_u64: u64, deserialize_u128 => visit_u128: u128
    }
    numbers! { deserialize_f32 => visit_f32: f32, deserialize_f64 => visit_f64: f64 }
    forward_to_deserialize_any! {
        char str string bytes byte_buf unit unit_struct tuple tuple_struct map struct identifier
    }
}

impl IntoDeserializer<'_, FieldError> for Value {
    type Deserializer = Self;
    fn into_deserializer(self) -> Self {
        self
    }
}

/// The fields of a form, each with everything sent under its name.
struct Fields(std::vec::IntoIter<(String, Value)>, Option<(String, Value)>);

impl<'de> MapAccess<'de> for Fields {
    type Error = FieldError;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, FieldError> {
        self.1 = self.0.next();
        let Some((name, _)) = &self.1 else { return Ok(None) };
        seed.deserialize(name.clone().into_deserializer()).map(Some)
    }
    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value, FieldError> {
        let Some((name, value)) = self.1.take() else { return Err(FieldError::new("invalid", "a value without a name")) };
        let blank = value.is_blank();
        seed.deserialize(value).map_err(|mut e| {
            if blank {
                e = FieldError::new("required", "missing");
            }
            e.field = name;
            e
        })
    }
}

/// A whole form, before it is known what it fills.
struct Form<'a> {
    sent: &'a [(String, Part)],
    /// Fields that sent nothing: a checkbox that isn't ticked, a list without items.
    silent: &'a [String],
}

impl Form<'_> {
    fn fields(&self) -> Fields {
        let mut fields: Vec<(String, Value)> = Vec::new();
        let mut places = std::collections::HashMap::new();
        for (name, part) in self.sent {
            let name = name.trim_end_matches("[]");
            let at = *places.entry(name).or_insert_with(|| {
                fields.push((name.to_owned(), Value(Vec::new())));
                fields.len() - 1
            });
            fields[at].1.0.push(part.clone());
        }
        fields.extend(self.silent.iter().map(|name| (name.clone(), Value(Vec::new()))));
        Fields(fields.into_iter(), None)
    }
}

impl<'de> Deserializer<'de> for Form<'_> {
    type Error = FieldError;

    fn deserialize_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value, FieldError> {
        v.visit_map(self.fields())
    }
    fn deserialize_option<V: Visitor<'de>>(self, v: V) -> Result<V::Value, FieldError> {
        v.visit_some(self)
    }
    fn deserialize_unit<V: Visitor<'de>>(self, v: V) -> Result<V::Value, FieldError> {
        v.visit_unit()
    }
    fn deserialize_unit_struct<V: Visitor<'de>>(self, _: &'static str, v: V) -> Result<V::Value, FieldError> {
        v.visit_unit()
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(self, _: &'static str, v: V) -> Result<V::Value, FieldError> {
        v.visit_newtype_struct(self)
    }
    /// `Vec<(String, String)>`: everything as it was sent.
    fn deserialize_seq<V: Visitor<'de>>(self, v: V) -> Result<V::Value, FieldError> {
        let pairs = self.sent.iter().map(|(name, part)| (name.clone(), Value(vec![part.clone()])));
        MapDeserializer::new(pairs).deserialize_seq(v)
    }
    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
        tuple tuple_struct map struct enum identifier ignored_any
    }
}

/// Read what a form sent into `T`.
pub(crate) fn read<T: DeserializeOwned>(sent: &[(String, Part)]) -> Result<T, FieldError> {
    let mut silent: Vec<String> = Vec::new();
    loop {
        match T::deserialize(Form { sent, silent: &silent }) {
            // A missing field: try again saying it sent nothing, which a `bool` and
            // a `Vec` accept. Fields with a `#[serde(default)]` don't get here.
            Err(e) if e.rule == "required" && !silent.contains(&e.field) && !sent.iter().any(|(n, _)| n.trim_end_matches("[]") == e.field) => {
                silent.push(e.field);
            }
            result => return result,
        }
    }
}

/// Read `a=1&b=2` into `T`.
pub(crate) fn read_urlencoded<T: DeserializeOwned>(text: &[u8]) -> Result<T, FieldError> {
    let pairs: Vec<(String, String)> = serde_urlencoded::from_bytes(text).map_err(|e| FieldError::new("invalid", e.to_string()))?;
    read(&pairs.into_iter().map(|(name, text)| (name, Part::Text(text))).collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{Date, Timestamp};
    use serde::Deserialize;
    use std::collections::HashMap;

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(rename_all = "lowercase")]
    enum Plan {
        Free,
        Pro,
    }

    fn yes() -> bool {
        true
    }

    #[derive(Debug, Deserialize)]
    struct In {
        name: String,
        subscribe: bool,
        #[serde(default = "yes")]
        visible: bool,
        age: Option<u8>,
        price: Option<f64>,
        born: Option<Date>,
        at: Option<Timestamp>,
        plan: Option<Plan>,
        note: Option<String>,
        tags: Vec<String>,
        years: Option<Vec<i32>>,
    }

    fn read_in(text: &str) -> Result<In, FieldError> {
        read_urlencoded(text.as_bytes())
    }

    #[test]
    fn checkboxes() {
        for (text, ticked) in [("on", true), ("1", true), ("true", true), ("Yes", true), ("off", false), ("0", false), ("", false)] {
            assert_eq!(read_in(&format!("name=a&subscribe={text}")).unwrap().subscribe, ticked, "{text}");
        }
        let form = read_in("name=a").unwrap();
        assert!(!form.subscribe && form.visible, "a default of the struct wins");
        assert!(read_in("name=a&subscribe=0&subscribe=1").unwrap().subscribe, "a hidden input before the box");
        assert_eq!(read_in("name=a&subscribe=maybe").unwrap_err().rule, "boolean");
    }

    #[test]
    fn blank_fields_are_none() {
        let form = read_in("name=&age=&price=+&born=&at=&plan=&note=&years=").unwrap();
        assert_eq!(form.name, "");
        assert!(
            form.age.is_none() && form.price.is_none() && form.born.is_none() && form.at.is_none() && form.plan.is_none() && form.note.is_none() && form.years.is_none()
        );
        assert_eq!(read_in("name=a&age=+7+").unwrap().age, Some(7));
    }

    #[test]
    fn lists() {
        let form = read_in("name=a&tags=x&tags=y&years%5B%5D=1&years%5B%5D=2").unwrap();
        assert_eq!((form.tags, form.years), (vec!["x".to_string(), "y".to_string()], Some(vec![1, 2])));
        assert!(read_in("name=a").unwrap().tags.is_empty());
    }

    #[test]
    fn errors_name_the_field() {
        let error = |text: &str| {
            let e = read_in(text).unwrap_err();
            (e.field, e.rule)
        };
        let is = |field: &str, rule: &'static str| (field.to_string(), rule);
        assert_eq!(error("name=a&age=abc"), is("age", "integer"));
        assert_eq!(error("name=a&age=1.5"), is("age", "integer"));
        assert_eq!(error("name=a&age=300"), is("age", "integer_between"));
        assert_eq!(error("name=a&age=-1"), is("age", "integer_between"));
        assert_eq!(error("name=a&price=x"), is("price", "number"));
        assert_eq!(error("name=a&price=NaN"), is("price", "number"));
        assert_eq!(error("name=a&born=x"), is("born", "date"));
        assert_eq!(error("name=a&at=x"), is("at", "datetime"));
        assert_eq!(error("name=a&plan=gold"), is("plan", "one_of"));
        assert_eq!(error("name=a&years=1&years=x"), is("years", "integer"));
        assert_eq!(error("age=1"), is("name", "required"));

        #[derive(Debug, Deserialize)]
        struct Must {
            #[allow(dead_code)]
            age: u32,
        }
        for text in ["", "age="] {
            assert_eq!(read_urlencoded::<Must>(text.as_bytes()).unwrap_err().rule, "required", "{text}");
        }
    }

    #[test]
    fn maps_and_pairs() {
        let map: HashMap<String, String> = read_urlencoded(b"a=1&b=2&a=3").unwrap();
        assert_eq!((map["a"].as_str(), map["b"].as_str()), ("3", "2"));
        let pairs: Vec<(String, String)> = read_urlencoded(b"a=1&a=2").unwrap();
        assert_eq!(pairs, [("a".to_string(), "1".to_string()), ("a".to_string(), "2".to_string())]);
        read_urlencoded::<()>(b"").unwrap();
        assert_eq!(read_urlencoded::<Option<HashMap<String, u8>>>(b"a=1").unwrap().unwrap()["a"], 1);
    }
}
