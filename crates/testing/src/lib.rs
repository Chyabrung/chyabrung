//! # chyabrung-testing
//!
//! Tests for Chyabrung apps: fast in-process requests, and also databases,
//! snapshots, WebSockets, load tests and a real browser.
//!
//! ```
//! use chyabrung_core::prelude::*;
//! use chyabrung_testing::TestClient;
//!
//! # #[tokio::main(flavor = "current_thread")] async fn main() {
//! let app = App::bare().routes(|route| {
//!     route.get("/", || async { "Hello" });
//!     route.post("/echo", |Json(v): Json<serde_json::Value>| async move { Json(v) });
//! });
//! let client = TestClient::new(app);
//!
//! client.get("/").send().await.assert_ok().assert_see("Hello");
//! client
//!     .post("/echo")
//!     .json(&serde_json::json!({"name": "Ann"}))
//!     .send()
//!     .await
//!     .assert_status(200)
//!     .assert_json_path("name", "Ann");
//! # }
//! ```
//!
//! The client keeps a cookie jar, so session-based flows work across requests.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod browser;
#[cfg(feature = "db")]
mod database;
mod load;
mod server;
mod snapshot;

pub use browser::BrowserPage;
#[cfg(feature = "db")]
pub use database::{test_db, test_db_on, test_db_with};
pub use load::{LoadReport, LoadTest};
pub use server::{TestServer, TestSocket};
pub use snapshot::assert_snapshot;

use bytes::Bytes;
use chyabrung_core::debug::{collect_queries, QueryLog};
use chyabrung_core::handler::MessageTest;
use chyabrung_core::{App, AppService, Body};

/// Control the app clock in a `#[chyabrung::test]`, instead of sleeping:
/// `travel(5.minutes())`, `travel_to(...)`, `freeze_time()`, `travel_back()`.
pub use chyabrung_core::clock::{freeze_second, freeze_time, travel, travel_back, travel_to};
use http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// An in-process HTTP client for an [`App`].
#[derive(Clone)]
pub struct TestClient {
    svc: AppService,
    jar: Arc<Mutex<HashMap<String, String>>>,
    host: Option<HeaderValue>,
}

impl std::fmt::Debug for TestClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestClient").finish_non_exhaustive()
    }
}

impl TestClient {
    /// Build the app. Panics with the router error if routes conflict (this is a test helper).
    pub fn new(app: App) -> Self {
        match app.into_service() {
            Ok(svc) => Self::from_service(svc),
            Err(e) => panic!("TestClient: the app failed to build: {}", e.message()),
        }
    }

    /// Wrap an already compiled service.
    pub fn from_service(svc: AppService) -> Self {
        Self { svc, jar: Arc::new(Mutex::new(HashMap::new())), host: None }
    }

    /// Visit the app at this address, such as that of a tenant:
    /// `TestClient::new(app).host("acme.localhost")`.
    pub fn host(mut self, host: &str) -> Self {
        match HeaderValue::from_str(host) {
            Ok(host) => self.host = Some(host),
            Err(_) => panic!("TestClient: `{host}` is not a valid host"),
        }
        self
    }

    /// The underlying service.
    pub fn service(&self) -> &AppService {
        &self.svc
    }

    /// Start a request.
    pub fn request(&self, method: Method, path: &str) -> TestRequest {
        TestRequest {
            client: self.clone(),
            method,
            path: path.to_string(),
            headers: self.host.iter().map(|host| (header::HOST, host.clone())).collect(),
            body: Bytes::new(),
            extensions: http::Extensions::new(),
            multipart: Vec::new(),
            message: false,
        }
    }
    /// `GET`.
    pub fn get(&self, path: &str) -> TestRequest {
        self.request(Method::GET, path)
    }
    /// `POST`.
    pub fn post(&self, path: &str) -> TestRequest {
        self.request(Method::POST, path)
    }
    /// `PUT`.
    pub fn put(&self, path: &str) -> TestRequest {
        self.request(Method::PUT, path)
    }
    /// `PATCH`.
    pub fn patch(&self, path: &str) -> TestRequest {
        self.request(Method::PATCH, path)
    }
    /// `DELETE`.
    pub fn delete(&self, path: &str) -> TestRequest {
        self.request(Method::DELETE, path)
    }

    /// Send a message to the app's own handlers, as if another service sent
    /// it. For an event, the answer is that of the first handler that fails.
    ///
    /// ```ignore
    /// client.message("orders.total").json(&json!({ "order": 7 })).send().await.assert_ok();
    /// ```
    pub fn message(&self, name: &str) -> TestRequest {
        TestRequest { message: true, ..self.request(Method::POST, &format!("/{name}")) }
    }

    /// Open a [live page](chyabrung_core::live), to call its actions:
    ///
    /// ```ignore
    /// let page = client.live("/todos").await;
    /// page.set("title", "Milk").call("add", ()).await.assert_see("Milk");
    /// ```
    pub async fn live(&self, path: &str) -> LiveTest {
        let response = self.get(path).html().send().await;
        LiveTest {
            client: self.clone(),
            path: path.to_string(),
            state: state_of(&response),
            set: serde_json::Map::new(),
            response,
        }
    }

    /// A cookie currently in the jar.
    pub fn cookie(&self, name: &str) -> Option<String> {
        self.lock().get(name).cloned()
    }

    /// Clear the cookie jar.
    pub fn clear_cookies(&self) {
        self.lock().clear();
    }

    /// The jar as a `Cookie` header, unless it is empty.
    fn cookie_header(&self) -> Option<HeaderValue> {
        let all: Vec<String> = self.lock().iter().map(|(k, v)| format!("{k}={v}")).collect();
        HeaderValue::from_str(&all.join("; ")).ok().filter(|v| !v.is_empty())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        match self.jar.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        }
    }
}

const BOUNDARY: &str = "chyabrung-test-form-boundary";

/// A file for [`TestRequest::attach`].
#[derive(Debug, Clone)]
pub struct TestFile {
    name: String,
    data: Bytes,
}

impl TestFile {
    /// A file with this name and contents.
    pub fn new(name: &str, data: impl Into<Bytes>) -> Self {
        Self { name: name.into(), data: data.into() }
    }

    /// A tiny PNG image.
    pub fn image(name: &str) -> Self {
        const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\0\0\0\rIDATx\x9cc\xf8\xcf\xc0\xf0\x1f\0\x05\0\x01\xff\x89\x99=\x1d\0\0\0\0IEND\xaeB`\x82";
        Self::new(name, PNG)
    }

    /// A file read from disk, for example from `tests/fixtures/`.
    pub fn from_path(path: impl AsRef<std::path::Path>) -> Self {
        let path = path.as_ref();
        match std::fs::read(path) {
            Ok(data) => Self::new(&path.file_name().unwrap_or_default().to_string_lossy(), data),
            Err(e) => panic!("TestFile: can't read {}: {e}", path.display()),
        }
    }
}

/// A request being built.
#[derive(Debug, Clone)]
pub struct TestRequest {
    client: TestClient,
    method: Method,
    path: String,
    headers: HeaderMap,
    body: Bytes,
    extensions: http::Extensions,
    multipart: Vec<u8>,
    /// For a handler of messages, not for a route.
    message: bool,
}

impl TestRequest {
    /// Set a header.
    pub fn header(mut self, name: &str, value: &str) -> Self {
        match (HeaderName::from_bytes(name.as_bytes()), HeaderValue::from_str(value)) {
            (Ok(n), Ok(v)) => self.headers.insert(n, v),
            _ => panic!("TestClient: `{name}: {value}` is not a valid header"),
        };
        self
    }
    /// `Authorization: Bearer <token>`.
    pub fn bearer(self, token: &str) -> Self {
        self.header("authorization", &format!("Bearer {token}"))
    }
    /// Send the CSRF token from the `chy_csrf` cookie as `X-CSRF-Token`, the
    /// way a front end does for apps using `csrf()`. The cookie is set by
    /// any earlier response, so make one request (e.g. a `GET`) first.
    pub fn csrf(self) -> Self {
        match self.client.cookie("chy_csrf") {
            Some(token) => self.header("x-csrf-token", &token),
            None => self,
        }
    }
    /// `Accept: text/html` (browser-like).
    pub fn html(self) -> Self {
        self.header("accept", "text/html")
    }
    /// Set the `Host` header (for tenancy tests).
    pub fn host(self, host: &str) -> Self {
        self.header("host", host)
    }
    /// Send a JSON body.
    pub fn json<T: Serialize>(mut self, value: &T) -> Self {
        self.body = Bytes::from(serde_json::to_vec(value).unwrap_or_default());
        self.header("content-type", "application/json")
    }
    /// Send a URL-encoded form body.
    pub fn form<T: Serialize>(mut self, value: &T) -> Self {
        match serde_urlencoded::to_string(value) {
            Ok(body) => self.body = body.into(),
            Err(e) => panic!("TestClient: a form has only plain fields, no lists or objects ({e}); use `.field(name, value)` for them"),
        }
        self.header("content-type", "application/x-www-form-urlencoded")
    }
    /// Add a text field to a form with files (`multipart/form-data`).
    pub fn field(self, name: &str, value: &str) -> Self {
        self.part(&format!("name=\"{name}\""), value.as_bytes())
    }
    /// Attach a file, like a file input in a form does:
    /// `.attach("avatar", TestFile::image("me.png"))`. Call it again for more files.
    pub fn attach(self, name: &str, file: TestFile) -> Self {
        self.part(&format!("name=\"{name}\"; filename=\"{}\"", file.name.replace('"', "%22")), &file.data)
    }
    fn part(mut self, disposition: &str, data: &[u8]) -> Self {
        let head = format!("--{BOUNDARY}\r\nContent-Disposition: form-data; {disposition}\r\n\r\n");
        self.multipart.extend_from_slice(head.as_bytes());
        self.multipart.extend_from_slice(data);
        self.multipart.extend_from_slice(b"\r\n");
        self.header("content-type", &format!("multipart/form-data; boundary={BOUNDARY}"))
    }
    /// Send a raw body.
    pub fn body(mut self, body: impl Into<Bytes>) -> Self {
        self.body = body.into();
        self
    }
    /// Insert a request extension directly (e.g. a fake identity).
    pub fn extension<T: Clone + Send + Sync + 'static>(mut self, value: T) -> Self {
        self.extensions.insert(value);
        self
    }
    /// Send the request from this address: `.with_ip([203, 0, 113, 7])`.
    pub fn with_ip(self, ip: impl Into<std::net::IpAddr>) -> Self {
        self.extension(chyabrung_core::ConnectInfo((ip.into(), 5000).into()))
    }
    /// Act as an authenticated user, bypassing auth middleware.
    #[cfg(feature = "auth")]
    pub fn acting_as(self, identity: chyabrung_auth::Identity) -> Self {
        self.extension(identity)
    }

    /// Send the request.
    pub async fn send(mut self) -> TestResponse {
        if !self.multipart.is_empty() {
            self.multipart.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
            self.body = std::mem::take(&mut self.multipart).into();
        }
        let cookies = self.client.cookie_header();
        let mut req = http::Request::new(Body::from(self.body));
        *req.method_mut() = self.method;
        *req.uri_mut() = match self.path.parse() {
            Ok(uri) => uri,
            Err(e) => panic!("TestClient: `{}` is not a valid path ({e}): write a space as `%20`", self.path),
        };
        *req.headers_mut() = self.headers;
        *req.extensions_mut() = self.extensions;
        if let Some(cookies) = cookies.filter(|_| !req.headers().contains_key(header::COOKIE)) {
            req.headers_mut().insert(header::COOKIE, cookies);
        }
        let log = QueryLog::default();
        let svc = self.client.svc.clone();
        let res = collect_queries(log.clone(), async move {
            if !self.message {
                return svc.call(req).await;
            }
            match svc.state::<MessageTest>().cloned() {
                Some(messages) => (messages.0)(svc, req).await,
                None => panic!("the app handles no messages: add `.service(Service::new(\"name\", messages))`"),
            }
        })
        .await;
        let (parts, body) = res.into_parts();
        {
            let mut jar = self.client.lock();
            for sc in parts.headers.get_all(header::SET_COOKIE) {
                if let Ok(s) = sc.to_str() {
                    let first = s.split(';').next().unwrap_or("");
                    if let Some((k, v)) = first.split_once('=') {
                        if s.contains("Max-Age=0") {
                            jar.remove(k.trim());
                        } else {
                            jar.insert(k.trim().to_string(), v.to_string());
                        }
                    }
                }
            }
        }
        let body = body.to_bytes().await.unwrap_or_default();
        let csrf = self.client.cookie("chy_csrf");
        TestResponse { status: parts.status, headers: parts.headers, body, queries: log, csrf, hidden: Vec::new() }
    }
}

/// A response with fluent assertions. Assertions panic with a helpful
/// message that includes the response body.
#[derive(Debug, Clone)]
pub struct TestResponse {
    /// Status.
    pub status: StatusCode,
    /// Headers.
    pub headers: HeaderMap,
    /// Body.
    pub body: Bytes,
    queries: QueryLog,
    csrf: Option<String>,
    /// JSON fields that are left out of a snapshot.
    hidden: Vec<String>,
}

impl TestResponse {
    /// Body as text.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    /// Body as JSON.
    pub fn json<T: DeserializeOwned>(&self) -> T {
        match serde_json::from_slice(&self.body) {
            Ok(v) => v,
            Err(e) => panic!("response is not the expected JSON ({e}):\n{}", self.text()),
        }
    }
    /// A header value.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }

    /// The SQL this request ran, in order.
    pub fn queries(&self) -> Vec<String> {
        self.queries.queries().all.into_iter().map(|q| q.sql).collect()
    }

    /// Assert that the request ran at most `max` queries.
    #[track_caller]
    pub fn assert_max_queries(self, max: usize) -> Self {
        let queries = self.queries();
        assert!(queries.len() <= max, "expected at most {max} queries, but {} ran:\n  {}", queries.len(), queries.join("\n  "));
        self
    }

    /// Assert that the request did not run a query for every row of a list,
    /// or the same query twice.
    #[track_caller]
    pub fn assert_no_repeated_queries(self) -> Self {
        use chyabrung_core::performance::{check, Kind};
        let found: Vec<String> = check(&self.queries.queries())
            .iter()
            .filter(|f| matches!(f.kind, Kind::PerRow | Kind::Duplicate))
            .map(|f| f.text())
            .collect();
        assert!(found.is_empty(), "repeated queries:\n\n{}", found.join("\n\n"));
        self
    }

    /// Assert the status code.
    #[track_caller]
    pub fn assert_status(self, code: u16) -> Self {
        assert_eq!(self.status.as_u16(), code, "unexpected status; body:\n{}", self.text());
        self
    }
    /// Assert a 2xx status.
    #[track_caller]
    pub fn assert_ok(self) -> Self {
        assert!(self.status.is_success(), "expected 2xx, got {}; body:\n{}", self.status, self.text());
        self
    }
    /// Assert 404.
    #[track_caller]
    pub fn assert_not_found(self) -> Self {
        self.assert_status(404)
    }
    /// Assert 401.
    #[track_caller]
    pub fn assert_unauthorized(self) -> Self {
        self.assert_status(401)
    }
    /// Assert 403.
    #[track_caller]
    pub fn assert_forbidden(self) -> Self {
        self.assert_status(403)
    }
    /// Assert the body contains `text`.
    #[track_caller]
    pub fn assert_see(self, text: &str) -> Self {
        assert!(self.text().contains(text), "expected body to contain {text:?}; body:\n{}", self.text());
        self
    }
    /// Assert the body does not contain `text`.
    #[track_caller]
    pub fn assert_dont_see(self, text: &str) -> Self {
        assert!(!self.text().contains(text), "expected body NOT to contain {text:?}; body:\n{}", self.text());
        self
    }
    /// Assert a header value.
    #[track_caller]
    pub fn assert_header(self, name: &str, value: &str) -> Self {
        assert_eq!(self.header(name), Some(value), "header {name}");
        self
    }
    /// Assert a redirect to `location`.
    #[track_caller]
    pub fn assert_redirect(self, location: &str) -> Self {
        assert!(self.status.is_redirection(), "expected a redirect, got {}", self.status);
        assert_eq!(self.header("location"), Some(location));
        self
    }
    /// Assert the JSON body equals `expected`.
    #[track_caller]
    pub fn assert_json(self, expected: serde_json::Value) -> Self {
        let actual: serde_json::Value = self.json();
        assert_eq!(actual, expected);
        self
    }
    /// Assert a dotted JSON path (`"data.0.name"`) equals a value.
    #[track_caller]
    pub fn assert_json_path(self, path: &str, expected: impl Into<serde_json::Value>) -> Self {
        let actual: serde_json::Value = self.json();
        let mut cur = &actual;
        for seg in path.split('.') {
            cur = match seg.parse::<usize>() {
                Ok(i) => &cur[i],
                Err(_) => &cur[seg],
            };
        }
        assert_eq!(cur, &expected.into(), "JSON path `{path}` in:\n{actual}");
        self
    }
    /// Assert a 422 response with an error for `field`.
    #[track_caller]
    pub fn assert_invalid(self, field: &str) -> Self {
        let this = self.assert_status(422);
        let v: serde_json::Value = this.json();
        assert!(
            v["error"]["details"]["fields"].get(field).is_some(),
            "expected a validation error for `{field}`:\n{v}"
        );
        this
    }
}

/// An open live page, made by [`TestClient::live`].
#[derive(Debug, Clone)]
pub struct LiveTest {
    client: TestClient,
    path: String,
    state: Option<String>,
    set: serde_json::Map<String, serde_json::Value>,
    /// The page, or the answer to the last action.
    pub response: TestResponse,
}

fn state_of(page: &TestResponse) -> Option<String> {
    let html = page.text();
    let (_, rest) = html.split_once("<template id=\"chy-live\" data-state=\"")?;
    Some(rest.split_once('"')?.0.to_string())
}

impl LiveTest {
    /// The encrypted state of the page.
    #[track_caller]
    pub fn state(&self) -> &str {
        match &self.state {
            Some(state) => state,
            None => panic!(
                "{} is not a live page ({}):\n{}",
                self.path,
                self.response.status,
                self.response.text()
            ),
        }
    }

    /// Type `value` in the input with `chy:model="field"`. It is sent with
    /// the next action.
    pub fn set(mut self, field: &str, value: impl Serialize) -> Self {
        self.set.insert(
            field.to_string(),
            serde_json::to_value(value).unwrap_or_default(),
        );
        self
    }

    /// Call an action: `call("add", ())`, `call("delete", 5)` or
    /// `call("move_to", (5, "done"))`.
    pub async fn call(self, action: &str, args: impl Serialize) -> Self {
        let args = match serde_json::to_value(args).unwrap_or_default() {
            serde_json::Value::Null => serde_json::json!([]),
            serde_json::Value::Array(list) => serde_json::Value::Array(list),
            one => serde_json::json!([one]),
        };
        self.send(serde_json::json!([action, args])).await
    }

    /// Send what was [`set`](Self::set) without an action, like `chy:model.live` does.
    pub async fn refresh(self) -> Self {
        self.send(serde_json::Value::Null).await
    }

    async fn send(mut self, call: serde_json::Value) -> Self {
        let body = serde_json::json!({ "state": self.state(), "set": std::mem::take(&mut self.set), "call": call });
        self.response = self
            .client
            .post(&self.path)
            .csrf()
            .header("x-chy-live", "1")
            .json(&body)
            .send()
            .await;
        if let Some(state) = state_of(&self.response) {
            self.state = Some(state);
        }
        self
    }

    /// Assert the page contains `text`.
    #[track_caller]
    pub fn assert_see(mut self, text: &str) -> Self {
        self.response = self.response.assert_see(text);
        self
    }
    /// Assert the page does not contain `text`.
    #[track_caller]
    pub fn assert_dont_see(mut self, text: &str) -> Self {
        self.response = self.response.assert_dont_see(text);
        self
    }
    /// Assert a 2xx status.
    #[track_caller]
    pub fn assert_ok(mut self) -> Self {
        self.response = self.response.assert_ok();
        self
    }
    /// Assert the status code, e.g. `403` for an action the user may not call.
    #[track_caller]
    pub fn assert_status(mut self, code: u16) -> Self {
        self.response = self.response.assert_status(code);
        self
    }
    /// Assert the action went to `location`.
    #[track_caller]
    pub fn assert_redirect(mut self, location: &str) -> Self {
        self.response = self.response.assert_redirect(location);
        self
    }
}
