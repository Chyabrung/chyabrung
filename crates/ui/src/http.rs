use crate::window;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

/// `Result` with this crate's [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// A failed request, or anything else that went wrong in a script.
#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    /// The HTTP status, `0` when there was no answer.
    pub status: u16,
    /// What went wrong, as the server says it.
    pub message: String,
    fields: BTreeMap<String, Vec<String>>,
}

impl Error {
    /// An error with your own message.
    pub fn new(message: impl Into<String>) -> Self {
        Self { status: 0, message: message.into(), fields: BTreeMap::new() }
    }

    /// The message for an invalid field: `e.field("title")`.
    pub fn field(&self, name: &str) -> Option<&str> {
        self.fields.get(name)?.first().map(String::as_str)
    }

    fn from_response(status: u16, body: &str) -> Self {
        let json: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
        let error = &json["error"];
        Self {
            status,
            message: error["message"].as_str().map(str::to_owned).unwrap_or_else(|| format!("The server answered {status}")),
            fields: serde_json::from_value(error["details"]["fields"].clone()).unwrap_or_default(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl<E: std::error::Error> From<E> for Error {
    fn from(e: E) -> Self {
        Self::new(e.to_string())
    }
}

/// `GET` a URL of your app and read the JSON: `let posts: Vec<Post> = get("/api/posts").await?;`
pub async fn get<T: DeserializeOwned>(url: &str) -> Result<T> {
    request("GET", url, None).await
}

/// `POST` a value as JSON: `post::<Post>("/api/posts", &json!({ "title": title })).await?`.
/// Use `post::<()>` when the answer does not matter. The CSRF token is sent along.
pub async fn post<T: DeserializeOwned>(url: &str, body: &impl Serialize) -> Result<T> {
    request("POST", url, Some(serde_json::to_string(body)?)).await
}

/// `PUT` a value as JSON, like [`post`].
pub async fn put<T: DeserializeOwned>(url: &str, body: &impl Serialize) -> Result<T> {
    request("PUT", url, Some(serde_json::to_string(body)?)).await
}

/// `PATCH` a value as JSON, like [`post`].
pub async fn patch<T: DeserializeOwned>(url: &str, body: &impl Serialize) -> Result<T> {
    request("PATCH", url, Some(serde_json::to_string(body)?)).await
}

/// `DELETE` a URL: `delete("/api/posts/5").await?`.
pub async fn delete(url: &str) -> Result<()> {
    request("DELETE", url, None).await
}

fn cookie(cookies: &str, name: &str) -> Option<String> {
    cookies.split("; ").find_map(|c| c.strip_prefix(name)?.strip_prefix('=')).map(str::to_owned)
}

fn csrf_token() -> Option<String> {
    let document: web_sys::HtmlDocument = window().document()?.dyn_into().ok()?;
    cookie(&document.cookie().ok()?, "chy_csrf")
}

/// Whether `url` belongs to this site, so the token never goes elsewhere.
/// Browsers leave out tabs and line breaks: `/\t/evil.example` is `//evil.example`.
fn is_ours(url: &str) -> bool {
    url.starts_with('/') && !url.starts_with("//") && !url.starts_with("/\\") && !url.contains(|c: char| c.is_ascii_control())
}

fn no_answer(_: JsValue) -> Error {
    Error::new("Could not reach the server. Please try again.")
}

async fn request<T: DeserializeOwned>(method: &str, url: &str, body: Option<String>) -> Result<T> {
    let options = web_sys::RequestInit::new();
    options.set_method(method);
    let headers = web_sys::Headers::new().map_err(no_answer)?;
    let set = |name: &str, value: &str| headers.set(name, value).map_err(no_answer);
    set("accept", "application/json")?;
    if let Some(body) = &body {
        set("content-type", "application/json")?;
        options.set_body(&JsValue::from_str(body));
    }
    if method != "GET" && is_ours(url) {
        if let Some(token) = csrf_token() {
            set("x-csrf-token", &token)?;
        }
    }
    options.set_headers(&headers);
    let response = JsFuture::from(window().fetch_with_str_and_init(url, &options)).await.map_err(no_answer)?;
    let response: web_sys::Response = response.dyn_into().map_err(no_answer)?;
    let text = JsFuture::from(response.text().map_err(no_answer)?).await.map_err(no_answer)?.as_string().unwrap_or_default();
    if !response.ok() {
        return Err(Error::from_response(response.status(), &text));
    }
    // `()` accepts any answer.
    let text = if text.is_empty() || std::any::type_name::<T>() == "()" { "null" } else { &text };
    serde_json::from_str(text).map_err(|e| Error::new(format!("{url} did not answer with the expected JSON: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_servers_errors() {
        let e = Error::from_response(422, r#"{"error":{"message":"Invalid","details":{"fields":{"title":["Too short"]}}}}"#);
        assert_eq!((e.status, e.to_string().as_str(), e.field("title"), e.field("x")), (422, "Invalid", Some("Too short"), None));
        assert_eq!(Error::from_response(502, "<html>").message, "The server answered 502");
        let e: Error = "x".parse::<i32>().unwrap_err().into();
        assert_eq!(e.status, 0);
    }

    #[test]
    fn token_stays_on_the_site() {
        assert_eq!(cookie("a=1; chy_csrf=t=k", "chy_csrf").as_deref(), Some("t=k"));
        assert_eq!(cookie("not_chy_csrf=1", "chy_csrf"), None);
        assert!(is_ours("/api/x"));
        assert!(!is_ours("//evil.example/x") && !is_ours("https://evil.example"));
        assert!(!is_ours("/\t/evil.example/x") && !is_ours("/\n\\evil.example") && !is_ours("/\r/evil.example"));
    }
}
