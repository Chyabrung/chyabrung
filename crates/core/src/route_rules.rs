//! What a route asks of its address besides the pattern: rules for its
//! parameters (`.where_number("id")`), optional parameters (`{page?}`) and
//! versions (`route.version("1")`).

use crate::error::{Error, Result};
use crate::extract::FromRequestParts;
use crate::middleware::{Middleware, Next};
use crate::request::Request;
use crate::response::Response;
use futures_util::future::BoxFuture;
use http::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

// ---- parameters -------------------------------------------------------------------

/// A path segment that is one parameter: `{id}`, `{page?}` or `{*rest}`.
pub(crate) struct Param<'a> {
    pub(crate) name: &'a str,
    pub(crate) rest: bool,
    pub(crate) optional: bool,
}

pub(crate) fn param(segment: &str) -> Option<Param<'_>> {
    let inner = segment.strip_prefix('{')?.strip_suffix('}')?;
    if inner.contains(['{', '}']) {
        return None;
    }
    let (inner, rest) = inner.strip_prefix('*').map_or((inner, false), |n| (n, true));
    let (name, optional) = inner.strip_suffix('?').map_or((inner, false), |n| (n, true));
    Some(Param { name, rest, optional })
}

/// The parameters of a path, in order.
pub(crate) fn params(path: &str) -> impl Iterator<Item = Param<'_>> {
    path.split('/').filter_map(param)
}

/// The addresses of a path with optional parameters, longest first:
/// `/posts/{page?}` is `/posts/{page}` and `/posts`.
pub(crate) fn expand(path: &str) -> Vec<String> {
    let mut segments: Vec<String> = Vec::new();
    let mut required = 0;
    for segment in path.split('/') {
        match param(segment) {
            Some(p) if p.optional => segments.push(format!("{{{}}}", p.name)),
            _ => {
                segments.push(segment.to_string());
                required = segments.len();
            }
        }
    }
    let join = |n: usize| Some(segments[..n].join("/")).filter(|p| !p.is_empty()).unwrap_or_else(|| "/".into());
    (required..=segments.len()).rev().map(join).collect()
}

/// A path with numbers in place of the parameter names, and the names. Two
/// paths that match the same addresses have the same shape.
pub(crate) fn shape(path: &str) -> (String, Vec<String>) {
    let mut names = Vec::new();
    let shape: Vec<String> = path
        .split('/')
        .map(|segment| match param(segment) {
            Some(p) => {
                names.push(p.name.to_string());
                format!("{{{}{}}}", if p.rest { "*" } else { "" }, names.len() - 1)
            }
            None => segment.to_string(),
        })
        .collect();
    (shape.join("/"), names)
}

// ---- rules ------------------------------------------------------------------------

/// What the value of a parameter has to look like.
#[derive(Clone, Debug)]
pub(crate) enum Rule {
    Number,
    Alpha,
    AlphaNumeric,
    Uuid,
    Ulid,
    In(Vec<String>),
    Pattern(String, regex::Regex),
}

impl PartialEq for Rule {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Rule::In(a), Rule::In(b)) => a == b,
            (Rule::Pattern(a, _), Rule::Pattern(b, _)) => a == b,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }
}

impl Rule {
    pub(crate) fn pattern(pattern: &str) -> std::result::Result<Self, String> {
        regex::Regex::new(&format!(r"\A(?:{pattern})\z"))
            .map(|r| Rule::Pattern(pattern.to_string(), r))
            .map_err(|e| format!("`{pattern}` is not a valid pattern: {e}"))
    }

    pub(crate) fn passes(&self, value: &str) -> bool {
        let all = |ok: fn(&u8) -> bool| !value.is_empty() && value.as_bytes().iter().all(ok);
        match self {
            Rule::Number => all(u8::is_ascii_digit),
            Rule::Alpha => all(u8::is_ascii_alphabetic),
            Rule::AlphaNumeric => all(u8::is_ascii_alphanumeric),
            Rule::Uuid => value.len() == 36 && uuid::Uuid::try_parse(value).is_ok(),
            // 26 characters of Crockford's base 32; the first holds only 3 bits.
            Rule::Ulid => {
                value.len() == 26
                    && matches!(value.as_bytes()[0], b'0'..=b'7')
                    && all(|c| c.is_ascii_alphanumeric() && !matches!(c.to_ascii_uppercase(), b'I' | b'L' | b'O' | b'U'))
            }
            Rule::In(values) => values.iter().any(|v| v == value),
            Rule::Pattern(_, regex) => regex.is_match(value),
        }
    }

    /// The rule in the API docs.
    pub(crate) fn schema(&self) -> Value {
        match self {
            Rule::Number => json!({ "type": "integer", "minimum": 0 }),
            Rule::Alpha => json!({ "type": "string", "pattern": "^[a-zA-Z]+$" }),
            Rule::AlphaNumeric => json!({ "type": "string", "pattern": "^[a-zA-Z0-9]+$" }),
            Rule::Uuid => json!({ "type": "string", "format": "uuid" }),
            Rule::Ulid => json!({ "type": "string", "pattern": "^[0-7][0-9a-hjkmnp-tv-zA-HJKMNP-TV-Z]{25}$" }),
            Rule::In(values) => json!({ "type": "string", "enum": values }),
            Rule::Pattern(pattern, _) => json!({ "type": "string", "pattern": format!("^(?:{pattern})$") }),
        }
    }
}

// ---- versions ---------------------------------------------------------------------

/// The version of a route. Without a header, it is in the address.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Version {
    pub(crate) id: ApiVersion,
    pub(crate) header: Option<HeaderName>,
    /// Answers requests that do not name a version.
    pub(crate) default: bool,
}

impl Version {
    /// `1` or `v1`: letters, digits, dots, dashes and underscores.
    pub(crate) fn clean(version: &str) -> std::result::Result<String, String> {
        let id = without_v(version.trim());
        if id.is_empty() || !id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_')) {
            return Err(format!("`{version}` cannot be a version; write it like `route.version(\"1\")`"));
        }
        Ok(id.to_string())
    }

    /// The version this request names, when it is sent in a header.
    pub(crate) fn asked<'a>(&self, headers: &'a HeaderMap) -> Option<&'a str> {
        let value = headers.get(self.header.as_ref()?)?.to_str().unwrap_or("?");
        Some(without_v(value.trim()))
    }
}

fn without_v(version: &str) -> &str {
    version.strip_prefix(['v', 'V']).filter(|rest| rest.starts_with(|c: char| c.is_ascii_digit())).unwrap_or(version)
}

/// The version of the API this request is for, in routes of
/// [`route.version(...)`](crate::Route::version).
///
/// ```
/// # use chyabrung_core::prelude::*;
/// async fn index(version: ApiVersion) -> String {
///     if version == "1" { "the old list".into() } else { format!("the list of version {version}") }
/// }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiVersion(pub(crate) Arc<str>);

impl ApiVersion {
    /// The version without a `v`: `1`.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ApiVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl PartialEq<&str> for ApiVersion {
    fn eq(&self, other: &&str) -> bool {
        &*self.0 == *other
    }
}

impl FromRequestParts for ApiVersion {
    async fn from_request_parts(parts: &mut http::request::Parts) -> Result<Self> {
        parts
            .extensions
            .get::<ApiVersion>()
            .cloned()
            .ok_or_else(|| Error::internal("this route has no version; add it in `route.version(\"1\").group(...)`"))
    }
}

// ---- deprecation ------------------------------------------------------------------

/// Adds the `Deprecation` or `Sunset` header to every response.
pub(crate) struct Notice {
    name: &'static str,
    header: HeaderName,
    value: HeaderValue,
}

impl Notice {
    /// `Deprecation` (RFC 9745): since when nobody should start using this.
    pub(crate) fn deprecated(date: &str) -> std::result::Result<Self, String> {
        let value = HeaderValue::from_str(&format!("@{}", seconds("deprecated", date)?)).map_err(|e| e.to_string())?;
        Ok(Self { name: "deprecated", header: HeaderName::from_static("deprecation"), value })
    }

    /// `Sunset` (RFC 8594): the day this stops working.
    pub(crate) fn sunset(date: &str) -> std::result::Result<Self, String> {
        let day = UNIX_EPOCH + Duration::from_secs(seconds("sunset", date)?);
        let value = HeaderValue::from_str(&httpdate::fmt_http_date(day)).map_err(|e| e.to_string())?;
        Ok(Self { name: "sunset", header: HeaderName::from_static("sunset"), value })
    }
}

/// The start of a day in UTC, in seconds since 1970.
fn seconds(method: &str, date: &str) -> std::result::Result<u64, String> {
    let wrong = || format!("`.{method}(\"{date}\")` needs a date like `2027-06-30`");
    let day: jiff::civil::Date = date.parse().map_err(|_| wrong())?;
    let start = day.to_zoned(jiff::tz::TimeZone::UTC).map_err(|_| wrong())?;
    u64::try_from(start.timestamp().as_second()).map_err(|_| wrong())
}

impl Middleware for Notice {
    fn handle(&self, req: Request, next: Next) -> BoxFuture<'static, Response> {
        let (header, value) = (self.header.clone(), self.value.clone());
        Box::pin(async move {
            let mut res = next(req).await;
            res.headers_mut().insert(header, value);
            res
        })
    }

    fn name(&self) -> String {
        self.name.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optional_parameters_make_several_paths() {
        assert_eq!(expand("/posts"), ["/posts"]);
        assert_eq!(expand("/"), ["/"]);
        assert_eq!(expand("/{lang?}"), ["/{lang}", "/"]);
        assert_eq!(expand("/a/{y}/{m?}/{d?}"), ["/a/{y}/{m}/{d}", "/a/{y}/{m}", "/a/{y}"]);
    }

    #[test]
    fn shapes_forget_names() {
        assert_eq!(shape("/a/{id}/{*rest}"), ("/a/{0}/{*1}".to_string(), vec!["id".to_string(), "rest".to_string()]));
    }

    #[test]
    fn rules() {
        assert!(Rule::Number.passes("42") && !Rule::Number.passes("-1") && !Rule::Number.passes("4x"));
        assert!(Rule::Alpha.passes("abc") && !Rule::Alpha.passes("ab1"));
        assert!(Rule::AlphaNumeric.passes("ab1") && !Rule::AlphaNumeric.passes("a-b"));
        assert!(Rule::Uuid.passes("67e55044-10b1-426f-9247-bb680e5fe0c8") && !Rule::Uuid.passes("67e5504410b1426f9247bb680e5fe0c8"));
        assert!(Rule::Ulid.passes("01ARZ3NDEKTSV4RRFFQ69G5FAV") && !Rule::Ulid.passes("81ARZ3NDEKTSV4RRFFQ69G5FAV"));
        assert!(!Rule::Ulid.passes("é1ARZ3NDEKTSV4RRFFQ69G5FA"));
        let either = Rule::pattern("a|b").unwrap();
        assert!(either.passes("a") && either.passes("b") && !either.passes("ab") && !either.passes("a\n"));
        assert!(Rule::pattern("(").unwrap_err().contains("not a valid pattern"));
    }

    #[test]
    fn versions_and_dates() {
        assert_eq!(Version::clean("v1").unwrap(), "1");
        assert_eq!(Version::clean("2027-01-01").unwrap(), "2027-01-01");
        assert!(Version::clean("a/b").is_err() && Version::clean("").is_err());
        assert_eq!(Notice::deprecated("2027-01-01").ok().unwrap().value, "@1798761600");
        assert_eq!(Notice::sunset("2027-06-30").ok().unwrap().value, "Wed, 30 Jun 2027 00:00:00 GMT");
        assert!(Notice::sunset("30.06.2027").err().unwrap().contains("2027-06-30"));
    }
}
