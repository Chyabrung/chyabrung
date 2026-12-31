//! What travels between services.

use bytes::Bytes;
use chyabrung_core::extract::FromRequestParts;
use chyabrung_core::{Error, Result};
use http::request::Parts;
use http::{Request, StatusCode};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::BTreeMap;

/// The header with the number of a message, the same when it arrives twice.
pub(crate) const ID: &str = "message-id";
/// The header with the moment after which nobody waits for the answer.
pub(crate) const EXPIRES: &str = "expires-at";
/// The header with the key of a message, for its place in Kafka.
pub(crate) const KEY: &str = "message-key";

/// A message from another service.
///
/// Take it as an argument to read more than the data:
///
/// ```
/// # use chyabrung_core::prelude::*;
/// # use chyabrung_services::Message;
/// async fn paid(message: Message) {
///     println!("{} arrived with the id {}", message.name, message.id());
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// The name, such as `orders.paid`.
    pub name: String,
    /// The data, as JSON.
    pub data: Bytes,
    /// Extra values, such as `authorization`. Names are in lowercase.
    pub headers: BTreeMap<String, String>,
}

impl Message {
    /// A message with an id of its own and `data` as JSON.
    pub fn new(name: impl Into<String>, data: impl Serialize) -> Result<Self> {
        let name = name.into();
        let data = serde_json::to_vec(&data)
            .map_err(|e| Error::internal(format!("the data of `{name}` can't be sent as JSON: {e}")))?;
        let mut message = Self::received(name, data);
        message.headers.insert(ID.into(), uuid::Uuid::now_v7().to_string());
        Ok(message)
    }

    /// A message that arrived. Add what came with it to `headers`.
    pub fn received(name: impl Into<String>, data: impl Into<Bytes>) -> Self {
        Self { name: name.into(), data: data.into(), headers: BTreeMap::new() }
    }

    /// The id its sender gave it, or an empty text. It stays the same when
    /// the message arrives twice.
    pub fn id(&self) -> &str {
        self.header(ID).unwrap_or_default()
    }

    /// An extra value of the message.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(&name.to_ascii_lowercase()).map(String::as_str)
    }

    /// Read the data as a `T`.
    pub fn json<T: DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_slice(&self.data)
            .map_err(|e| Error::bad_request(format!("the data of `{}` can't be read: {e}", self.name)))
    }

    /// The message that is being handled, for middleware.
    pub fn of<B>(req: &Request<B>) -> Option<&Message> {
        req.extensions().get()
    }

    pub(crate) fn expired(&self) -> bool {
        self.header(EXPIRES).and_then(|at| at.parse::<u128>().ok()).is_some_and(|at| unix_ms() > at)
    }
}

pub(crate) fn unix_ms() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis())
}

impl FromRequestParts for Message {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        parts.extensions.get::<Message>().cloned().ok_or_else(|| {
            Error::internal("`Message` works in handlers of `messages.answer` and `messages.on`, not in routes")
        })
    }
}

/// The answer to a question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// `200`, or the status of the error.
    pub status: u16,
    /// The answer as JSON. For an error: `{"error": {"status", "code", "message"}}`.
    pub data: Bytes,
}

#[derive(serde::Deserialize)]
struct WireError {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    details: Option<serde_json::Value>,
}

#[derive(serde::Deserialize)]
struct Wire {
    error: WireError,
}

impl Reply {
    /// A good answer, from JSON.
    pub fn ok(data: impl Into<Bytes>) -> Self {
        Self { status: 200, data: data.into() }
    }

    /// An answer that says what went wrong.
    pub fn error(error: &Error) -> Self {
        let mut body = serde_json::json!({
            "status": error.status().as_u16(),
            "code": error.code(),
            "message": error.message(),
        });
        if let Some(details) = error.details() {
            body["details"] = details.clone();
        }
        let data = serde_json::json!({ "error": body }).to_string().into();
        Self { status: error.status().as_u16(), data }
    }

    /// The answer as a `T`, or the error it carries. An error of the visitor
    /// (`4xx`) keeps its status; a failure of the other service becomes a `502`.
    pub fn read<T: DeserializeOwned>(&self, name: &str) -> Result<T> {
        if self.status < 400 {
            let data: &[u8] = if self.data.is_empty() { b"null" } else { &self.data };
            return serde_json::from_slice(data).map_err(|e| {
                Error::new(StatusCode::BAD_GATEWAY, format!("the answer to `{name}` is not what was expected: {e}"))
            });
        }
        let wire = serde_json::from_slice::<Wire>(&self.data).ok().map(|w| w.error);
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::BAD_GATEWAY);
        let said = wire.as_ref().and_then(|w| w.message.clone());
        if status.is_server_error() && ![503, 504].contains(&self.status) {
            let said = said.unwrap_or_else(|| "no reason given".into());
            return Err(Error::new(StatusCode::BAD_GATEWAY, format!("the service that answers `{name}` failed: {said}")));
        }
        let mut error = Error::new(status, said.unwrap_or_else(|| format!("`{name}` was refused")));
        if let Some(wire) = wire {
            if let Some(code) = wire.code {
                error = error.with_code(code);
            }
            if let Some(details) = wire.details {
                error = error.with_details(details);
            }
        }
        Err(error)
    }
}

/// The parts of a name: `orders.paid` and `orders/paid` are the same.
fn parts(name: &str) -> impl Iterator<Item = &str> {
    name.split(['.', '/'])
}

/// Whether a name with `*` (one part) or `**` (all that follows) covers `name`.
pub(crate) fn matches(pattern: &str, name: &str) -> bool {
    // A device may have a dot in a word of its topic: `sensors/10.0.0.5/heat`.
    covers(pattern, parts(name)) || (name.contains('/') && covers(pattern, name.split('/')))
}

fn covers<'a>(pattern: &str, mut name: impl Iterator<Item = &'a str>) -> bool {
    for part in parts(pattern) {
        match (part, name.next()) {
            ("**", Some(_)) => return true,
            ("*", Some(_)) => {}
            (part, Some(n)) if part == n => {}
            _ => return false,
        }
    }
    name.next().is_none()
}

/// Whether one name could be covered by both patterns.
pub(crate) fn overlaps(a: &str, b: &str) -> bool {
    let (mut a, mut b) = (parts(a), parts(b));
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (Some("**"), Some(_)) | (Some(_), Some("**")) => return true,
            (Some(x), Some(y)) if x == y || x == "*" || y == "*" => {}
            _ => return false,
        }
    }
}

pub(crate) fn has_wildcard(name: &str) -> bool {
    name.contains('*')
}

/// Check a name, with `*` allowed only where a handler listens to events.
pub(crate) fn check_name(name: &str, wildcards: bool) -> Result<()> {
    let fail = |why: &str| Err(Error::internal(format!("`{name}` can't be the name of a message: {why}")));
    let all: Vec<&str> = parts(name).collect();
    for (i, part) in all.iter().enumerate() {
        if part.is_empty() {
            return fail("write words with a dot between them, such as `orders.paid`");
        }
        if part.contains('*') {
            if !wildcards {
                return fail("`*` works only in `messages.on`");
            }
            if *part == "**" && i + 1 < all.len() {
                return fail("`**` stands for everything that follows, so it must come last");
            }
            if *part != "*" && *part != "**" {
                return fail("`*` stands for a whole word, such as `orders.*`");
            }
        } else if !part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return fail("use letters, digits, `-` and `_`, with a dot between words");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_cover_names() {
        assert!(matches("orders.paid", "orders.paid"));
        assert!(matches("orders.paid", "orders/paid"));
        assert!(matches("orders.*", "orders.paid"));
        assert!(!matches("orders.*", "orders.paid.late"));
        assert!(!matches("orders.*", "orders"));
        assert!(matches("orders.**", "orders.paid.late"));
        assert!(!matches("orders.**", "orders"));
        assert!(matches("sensors/*/temperature", "sensors/kitchen/temperature"));
        assert!(!matches("orders.paid", "orders.paid.late"));
        assert!(matches("sensors.*.heat", "sensors/10.0.0.5/heat"));
        assert!(!matches("sensors.*.heat", "sensors.10.0.heat"));
    }

    #[test]
    fn finds_patterns_that_cover_the_same_name() {
        assert!(overlaps("orders.*", "orders.paid"));
        assert!(overlaps("orders.**", "orders.paid.late"));
        assert!(overlaps("*.paid", "orders.*"));
        assert!(!overlaps("orders.*", "orders.paid.late"));
        assert!(!overlaps("orders.paid", "orders.sent"));
        assert!(!overlaps("orders.**", "orders"));
    }

    #[test]
    fn names_are_checked() {
        assert!(check_name("orders.paid", false).is_ok());
        assert!(check_name("shop.v1.Orders/Find", false).is_ok());
        assert!(check_name("orders.*", true).is_ok());
        for (name, wildcards) in [("", true), ("orders.", true), ("a b", true), ("orders.*", false), ("a.**.b", true), ("a.b*", true)] {
            assert!(check_name(name, wildcards).is_err(), "{name}");
        }
    }

    #[test]
    fn errors_travel_with_their_details() {
        let error = Error::unprocessable("Not valid").with_details(serde_json::json!({ "email": ["is taken"] }));
        let back = Reply::error(&error).read::<()>("users.create").unwrap_err();
        assert_eq!((back.status().as_u16(), back.message(), back.code()), (422, "Not valid", "validation_failed"));
        assert_eq!(back.details().unwrap()["email"][0], "is taken");

        let back = Reply::error(&Error::internal("boom")).read::<()>("users.create").unwrap_err();
        assert_eq!(back.status().as_u16(), 502);
        assert!(back.message().contains("users.create") && back.message().contains("boom"));
    }

    #[test]
    fn an_empty_answer_is_nothing() {
        Reply::ok("").read::<()>("x").unwrap();
        assert_eq!(Reply::ok("").read::<Option<i32>>("x").unwrap(), None);
        assert_eq!(Reply::ok("\"no\"").read::<i32>("x").unwrap_err().status().as_u16(), 502);
    }
}
