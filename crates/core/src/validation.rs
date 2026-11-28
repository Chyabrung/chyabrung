//! Input validation.
//!
//! Describe the input of a request with a struct that derives `Validate`,
//! and take it as a handler argument. It is read from the query string
//! (`GET`, `DELETE`) or from the JSON or form body (`POST`, `PUT`, `PATCH`),
//! and checked; invalid input gets a `422` response listing every failing field:
//!
//! ```ignore
//! #[derive(Deserialize, Validate)]
//! struct SignUp {
//!     #[validate(required, min = 2, max = 50)]
//!     name: String,
//!     #[validate(required, email)]
//!     email: String,
//!     #[validate(regex = "^[a-z0-9_]+$", message = "Only lowercase letters, digits and _")]
//!     username: String,
//!     #[validate(custom = "not_reserved")]
//!     handle: String,
//! }
//!
//! async fn sign_up(input: SignUp) -> Result<Created<User>> { ... }
//! ```
//!
//! The input type reads the request body, so it must be the **last** argument.
//!
//! The JSON error looks like:
//! ```json
//! {"error":{"status":422,"code":"validation_failed","message":"The given data was invalid.",
//!   "details":{"fields":{"email":["The email field must be a valid email address."]}}}}
//! ```

use crate::error::{Error, Result};
use crate::extract::{Form, FromRequest, FromRequestParts, Query};
use crate::request::Request;
use crate::response::Json;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::BTreeMap;

/// The `M` of [`FromRequest`] for `#[derive(Validate)]` input types (generated code only).
#[doc(hidden)]
#[derive(Debug, Clone, Copy)]
pub struct ViaInput;

/// Read and validate a request's input: the query string for `GET`, `HEAD`,
/// `DELETE` and `OPTIONS`, otherwise the JSON or form body (by `Content-Type`).
/// `#[derive(Validate)]` makes input types call this when used as arguments.
pub async fn read_input<T: Validate + DeserializeOwned + Send>(req: Request) -> Result<T> {
    use http::Method;
    let from_query = matches!(*req.method(), Method::GET | Method::HEAD | Method::DELETE | Method::OPTIONS);
    let read = async {
        if from_query {
        let (mut parts, _) = req.into_parts();
        Query::<T>::from_request_parts(&mut parts).await.map(|q| q.0)
    } else {
        let ct = req
            .headers()
            .get(http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ct.starts_with("application/x-www-form-urlencoded") {
            Form::<T>::from_request(req).await.map(|f| f.0)
        } else if ct.starts_with("application/json") || (ct.starts_with("application/") && ct.contains("+json")) {
            Json::<T>::from_request(req).await.map(|j| j.0)
        } else {
            Err(Error::new(
                http::StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Send the data as JSON (`Content-Type: application/json`) or as a form (`application/x-www-form-urlencoded`)",
            )
            .with_code("unsupported_media_type"))
        }
        }
    };
    let input = read.await.map_err(missing_field_is_invalid)?;
    input.validate()?;
    Ok(input)
}

/// A field left out entirely is reported like any failed rule (`422` with
/// "The email field is required."), not as a broken request.
fn missing_field_is_invalid(e: Error) -> Error {
    let field = e
        .message()
        .split_once("missing field `")
        .and_then(|(_, rest)| rest.split_once('`'))
        .map(|(name, _)| name.to_string());
    match field {
        Some(name) => {
            let mut errors = ValidationErrors::new();
            errors.add(name.clone(), format!("The {} field is required.", name.replace('_', " ")));
            errors.into()
        }
        None => e,
    }
}

/// A type that can validate itself.
pub trait Validate {
    /// Validate, returning all failures.
    fn validate(&self) -> std::result::Result<(), ValidationErrors>;
}

impl<T: Validate> Validate for Vec<T> {
    fn validate(&self) -> std::result::Result<(), ValidationErrors> {
        let mut errs = ValidationErrors::new();
        for (i, item) in self.iter().enumerate() {
            if let Err(e) = item.validate() {
                errs.merge_nested(&i.to_string(), e);
            }
        }
        errs.into_result()
    }
}

impl<T: Validate> Validate for Option<T> {
    fn validate(&self) -> std::result::Result<(), ValidationErrors> {
        match self {
            Some(v) => v.validate(),
            None => Ok(()),
        }
    }
}

/// Validation failures keyed by field name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ValidationErrors {
    /// Messages for each failing field.
    pub fields: BTreeMap<String, Vec<String>>,
}

impl ValidationErrors {
    /// No errors yet.
    pub fn new() -> Self {
        Self::default()
    }
    /// Record a failure.
    pub fn add(&mut self, field: impl Into<String>, message: impl Into<String>) {
        self.fields.entry(field.into()).or_default().push(message.into());
    }
    /// Whether there are no failures.
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }
    /// Messages for one field.
    pub fn get(&self, field: &str) -> Option<&[String]> {
        self.fields.get(field).map(Vec::as_slice)
    }
    /// Merge errors of a nested value under `prefix.`.
    pub fn merge_nested(&mut self, prefix: &str, other: ValidationErrors) {
        for (k, v) in other.fields {
            self.fields.entry(format!("{prefix}.{k}")).or_default().extend(v);
        }
    }
    /// `Ok(())` when empty, otherwise `Err(self)`.
    pub fn into_result(self) -> std::result::Result<(), ValidationErrors> {
        if self.is_empty() {
            Ok(())
        } else {
            Err(self)
        }
    }
}

impl std::fmt::Display for ValidationErrors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let parts: Vec<String> = self.fields.iter().map(|(k, v)| format!("{k}: {}", v.join(", "))).collect();
        write!(f, "{}", parts.join("; "))
    }
}

impl From<ValidationErrors> for Error {
    fn from(e: ValidationErrors) -> Self {
        Error::unprocessable("The given data was invalid.")
            .with_details(serde_json::json!({ "fields": e.fields }))
    }
}

/// Rule helpers used by `#[derive(Validate)]`. Public so generated code can call them.
pub mod rules {
    use regex::Regex;
    use std::sync::OnceLock;

    /// Values that can be "present" (non-empty).
    pub trait Presence {
        /// Whether the value is present.
        fn is_present(&self) -> bool;
    }
    impl Presence for String {
        fn is_present(&self) -> bool {
            !self.trim().is_empty()
        }
    }
    impl Presence for &str {
        fn is_present(&self) -> bool {
            !self.trim().is_empty()
        }
    }
    impl<T: Presence> Presence for Option<T> {
        fn is_present(&self) -> bool {
            self.as_ref().map(Presence::is_present).unwrap_or(false)
        }
    }
    impl<T> Presence for Vec<T> {
        fn is_present(&self) -> bool {
            !self.is_empty()
        }
    }
    macro_rules! always_present {
        ($($t:ty),*) => { $(impl Presence for $t { fn is_present(&self) -> bool { true } })* };
    }
    always_present!(i8, i16, i32, i64, u8, u16, u32, u64, usize, isize, f32, f64, bool, char);
    impl Presence for serde_json::Value {
        fn is_present(&self) -> bool {
            !self.is_null()
        }
    }

    /// Values with a size: numbers (their value), strings (chars), collections (len).
    pub trait Measure {
        /// The size, or `None` to skip the rule (e.g. `None` options).
        fn measure(&self) -> Option<f64>;
        /// Unit for messages ("characters", "items" or "").
        fn unit(&self) -> &'static str;
    }
    impl Measure for String {
        fn measure(&self) -> Option<f64> {
            Some(self.chars().count() as f64)
        }
        fn unit(&self) -> &'static str {
            " characters"
        }
    }
    impl Measure for &str {
        fn measure(&self) -> Option<f64> {
            Some(self.chars().count() as f64)
        }
        fn unit(&self) -> &'static str {
            " characters"
        }
    }
    impl<T> Measure for Vec<T> {
        fn measure(&self) -> Option<f64> {
            Some(self.len() as f64)
        }
        fn unit(&self) -> &'static str {
            " items"
        }
    }
    impl<T: Measure> Measure for Option<T> {
        fn measure(&self) -> Option<f64> {
            self.as_ref().and_then(Measure::measure)
        }
        fn unit(&self) -> &'static str {
            self.as_ref().map(Measure::unit).unwrap_or("")
        }
    }
    macro_rules! numeric {
        ($($t:ty),*) => { $(impl Measure for $t {
            fn measure(&self) -> Option<f64> { Some(*self as f64) }
            fn unit(&self) -> &'static str { "" }
        })* };
    }
    numeric!(i8, i16, i32, i64, u8, u16, u32, u64, usize, isize, f32, f64);

    /// Values viewable as an optional string (for email / regex / url rules).
    pub trait AsStrOpt {
        /// The string, or `None` to skip.
        fn as_str_opt(&self) -> Option<&str>;
    }
    impl AsStrOpt for String {
        fn as_str_opt(&self) -> Option<&str> {
            Some(self)
        }
    }
    impl AsStrOpt for &str {
        fn as_str_opt(&self) -> Option<&str> {
            Some(self)
        }
    }
    impl<T: AsStrOpt> AsStrOpt for Option<T> {
        fn as_str_opt(&self) -> Option<&str> {
            self.as_ref().and_then(AsStrOpt::as_str_opt)
        }
    }

    /// A pragmatic email check (one `@`, non-empty local part, dotted domain, no spaces).
    pub fn email(s: &str) -> bool {
        let Some((local, domain)) = s.split_once('@') else { return false };
        !local.is_empty()
            && local.len() <= 64
            && !domain.contains('@')
            && domain.contains('.')
            && !domain.starts_with('.')
            && !domain.ends_with('.')
            && !domain.contains("..")
            && !s.chars().any(|c| c.is_whitespace() || c.is_control())
            && domain.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '.')
    }

    /// An absolute http(s) URL with a host.
    pub fn url(s: &str) -> bool {
        let rest = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://"));
        match rest {
            Some(r) => {
                let host = r.split(['/', '?', '#']).next().unwrap_or("");
                !host.is_empty() && !s.chars().any(char::is_whitespace)
            }
            None => false,
        }
    }

    /// Match `s` against a lazily compiled pattern cached in `cell`.
    /// An invalid pattern never matches (and logs an error once compiled).
    pub fn regex_match(cell: &'static OnceLock<Option<Regex>>, pattern: &str, s: &str) -> bool {
        let re = cell.get_or_init(|| match Regex::new(pattern) {
            Ok(r) => Some(r),
            Err(e) => {
                tracing::error!("invalid validation regex `{pattern}`: {e}");
                None
            }
        });
        re.as_ref().map(|r| r.is_match(s)).unwrap_or(false)
    }

    /// Re-exported so generated code does not need its own `regex` dependency.
    pub use regex::Regex as RegexType;
}

#[cfg(test)]
mod tests {
    use super::rules::*;
    use super::*;

    #[test]
    fn email_rule() {
        assert!(email("a@b.co"));
        assert!(email("first.last+tag@sub.example.org"));
        assert!(!email("nope"));
        assert!(!email("a@b"));
        assert!(!email("a b@c.com"));
        assert!(!email("@c.com"));
    }

    #[test]
    fn presence_and_measure() {
        assert!(!String::from("  ").is_present());
        assert!(Some("x".to_string()).is_present());
        assert!(!None::<String>.is_present());
        assert_eq!("héllo".to_string().measure(), Some(5.0));
        assert_eq!(None::<String>.measure(), None);
        assert_eq!(7u8.measure(), Some(7.0));
    }

    #[test]
    fn url_rule() {
        assert!(url("https://example.com/x"));
        assert!(!url("ftp://example.com"));
        assert!(!url("https://"));
    }

    #[test]
    fn errors_into_422() {
        let mut e = ValidationErrors::new();
        e.add("name", "required");
        let err: Error = e.into();
        assert_eq!(err.status(), http::StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(err.details().map(|d| d["fields"]["name"][0].clone()), Some(serde_json::json!("required")));
    }
}
