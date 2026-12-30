//! Answering requests in tests without using the network.

use crate::client::{Error, Response, SentFile};
use bytes::Bytes;
use crate::test_run::TestRun;
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

/// Answer the requests of this test instead of sending them.
///
/// ```ignore
/// #[chyabrung::test]
/// async fn shows_the_user() {
///     let http = client::fake().with("api.github.com/*", json!({ "login": "octocat" }));
///
///     let app = TestClient::new(my_app::app());
///     app.get("/github").send().await.assert_ok().assert_see("octocat");
///
///     http.assert_sent(|request| request.url().ends_with("/users/octocat"));
/// }
/// ```
///
/// Requests without a matching pattern get an empty 200. Keep the returned
/// value for as long as requests should be faked: when it is dropped, they
/// go out again.
///
/// # Panics
///
/// Outside a test run with `#[chyabrung::test]`.
#[track_caller]
pub fn fake() -> Fake {
    let Some(test) = TestRun::current() else {
        panic!("`client::fake()` works in tests: mark the test with #[chyabrung::test]");
    };
    let state = Arc::new(FakeState::default());
    test.set(state.clone());
    Fake { state }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
pub(crate) struct FakeState {
    replies: Mutex<Vec<(String, FakeReply)>>,
    /// URLs that really go out; `None` until stray requests are limited.
    allowed: Mutex<Option<Vec<String>>>,
    log: Mutex<Vec<(Request, Option<Response>)>>,
}

pub(crate) enum Answer {
    Reply(FakeResponse),
    Failed,
    Live,
}

impl FakeState {
    pub(crate) fn current() -> Option<Arc<Self>> {
        TestRun::current()?.get()
    }

    pub(crate) fn record(&self, request: Request) -> usize {
        let mut log = lock(&self.log);
        log.push((request, None));
        log.len() - 1
    }

    pub(crate) fn record_response(&self, index: usize, response: Response) {
        if let Some(entry) = lock(&self.log).get_mut(index) {
            entry.1 = Some(response);
        }
    }

    pub(crate) fn answer(&self, request: &Request) -> Result<Answer, Error> {
        let reply = lock(&self.replies).iter().find(|(p, _)| matches(p, request.url())).map(|(_, r)| r.clone());
        if let Some(reply) = reply {
            return reply.resolve(request);
        }
        match &*lock(&self.allowed) {
            None => Ok(Answer::Reply(response())),
            Some(allowed) if allowed.iter().any(|p| matches(p, request.url())) => Ok(Answer::Live),
            Some(_) => Err(Error::invalid(format!(
                "{} {} has no fake answer: add one with `.with(pattern, answer)`",
                request.method(),
                request.0.shown_url
            ))),
        }
    }
}

/// Whether the pattern (`*` is any text) is somewhere in the URL.
fn matches(pattern: &str, url: &str) -> bool {
    let mut rest = url;
    pattern.split('*').all(|part| match rest.find(part) {
        Some(at) => {
            rest = &rest[at + part.len()..];
            true
        }
        None => false,
    })
}

/// The running fake of a test, from [`fake`].
#[must_use = "requests are faked only while this value is kept: `let http = client::fake();`"]
pub struct Fake {
    state: Arc<FakeState>,
}

impl fmt::Debug for Fake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Fake").field("sent", &self.sent().len()).finish_non_exhaustive()
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        if let Some(test) = TestRun::current() {
            test.unset(&self.state);
        }
    }
}

impl Fake {
    /// Answer requests whose URL contains `pattern`, where `*` is any text.
    /// The first pattern that matches wins. The answer is a status (`503`),
    /// text, `json!`, a [`response()`], a [`sequence()`],
    /// [`failed_connection()`], or a closure `|request: &Request|` that
    /// returns one of these.
    pub fn with(self, pattern: impl Into<String>, reply: impl IntoFakeReply) -> Self {
        lock(&self.state.replies).push((pattern.into(), reply.into_fake_reply()));
        self
    }

    /// Fail requests that match no pattern, instead of an empty 200.
    pub fn prevent_stray_requests(self) -> Self {
        lock(&self.state.allowed).get_or_insert_with(Vec::new);
        self
    }

    /// Really send requests to these URLs, and fail all others that match no
    /// pattern: `.allow_stray_requests(["http://127.0.0.1:5000/*"])`.
    pub fn allow_stray_requests<P: Into<String>>(self, patterns: impl IntoIterator<Item = P>) -> Self {
        lock(&self.state.allowed).get_or_insert_with(Vec::new).extend(patterns.into_iter().map(Into::into));
        self
    }

    /// Every request so far, retries included.
    pub fn sent(&self) -> Vec<Request> {
        lock(&self.state.log).iter().map(|(r, _)| r.clone()).collect()
    }

    /// Every request that was answered, with its answer.
    pub fn recorded(&self) -> Vec<(Request, Response)> {
        lock(&self.state.log).iter().filter_map(|(q, r)| Some((q.clone(), r.clone()?))).collect()
    }

    fn list(&self) -> String {
        match self.sent() {
            none if none.is_empty() => "no requests were sent".into(),
            sent => format!("sent:\n{}", sent.iter().map(|r| format!("  {} {}\n", r.method(), r.0.shown_url)).collect::<String>()),
        }
    }

    /// Check that a request was sent for which `check` is true.
    #[track_caller]
    pub fn assert_sent(&self, check: impl Fn(&Request) -> bool) {
        assert!(self.sent().iter().any(check), "no request matches; {}", self.list());
    }

    /// Check that no request was sent for which `check` is true.
    #[track_caller]
    pub fn assert_not_sent(&self, check: impl Fn(&Request) -> bool) {
        assert!(!self.sent().iter().any(check), "a request matches that should not be sent; {}", self.list());
    }

    /// Check how many requests were sent, retries included.
    #[track_caller]
    pub fn assert_sent_count(&self, count: usize) {
        assert_eq!(self.sent().len(), count, "number of requests; {}", self.list());
    }

    /// Check that no requests were sent.
    #[track_caller]
    pub fn assert_nothing_sent(&self) {
        assert!(self.sent().is_empty(), "expected no requests; {}", self.list());
    }
}

/// A request as it was sent, in a test with [`fake`].
#[derive(Clone)]
pub struct Request(Arc<Sent>);

struct Sent {
    method: Method,
    url: String,
    shown_url: String,
    headers: HeaderMap,
    body: Bytes,
    data: Value,
    files: Vec<SentFile>,
}

impl Request {
    pub(crate) fn new(
        method: Method,
        url: String,
        shown_url: String,
        headers: HeaderMap,
        body: Bytes,
        data: Value,
        files: Vec<SentFile>,
    ) -> Self {
        Self(Arc::new(Sent { method, url, shown_url, headers, body, data, files }))
    }

    /// The method: `request.method() == Method::POST`.
    pub fn method(&self) -> &Method {
        &self.0.method
    }
    /// The complete URL, with the query.
    pub fn url(&self) -> &str {
        &self.0.url
    }
    /// A header.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers().get(name)?.to_str().ok()
    }
    /// Whether the header was sent with this value.
    pub fn has_header(&self, name: &str, value: &str) -> bool {
        self.header(name) == Some(value)
    }
    /// All headers.
    pub fn headers(&self) -> &HeaderMap {
        &self.0.headers
    }
    /// The body.
    pub fn body(&self) -> &[u8] {
        &self.0.body
    }
    /// The JSON or form fields: `request.data()["name"] == "Ann"`.
    pub fn data(&self) -> &Value {
        &self.0.data
    }
    /// The JSON body as a struct.
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, Error> {
        serde_json::from_slice(self.body()).map_err(|e| Error::decode(format!("The request is not the expected JSON: {e}")))
    }
    /// The attached files.
    pub fn files(&self) -> &[SentFile] {
        &self.0.files
    }
    /// Whether a file with this name was attached in this field.
    pub fn has_file(&self, field: &str, filename: &str) -> bool {
        self.files().iter().any(|f| f.field() == field && f.name() == filename)
    }
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("Request");
        d.field("method", self.method()).field("url", &self.0.shown_url).field("headers", self.headers()).finish_non_exhaustive()
    }
}

/// An answer for [`Fake::with`].
#[derive(Clone)]
pub struct FakeReply(Kind);

type Callback = Arc<dyn Fn(&Request) -> FakeReply + Send + Sync>;

#[derive(Clone)]
enum Kind {
    Response(FakeResponse),
    Failed,
    Sequence(Arc<Mutex<VecDeque<FakeReply>>>, Option<Box<FakeReply>>),
    Callback(Callback),
}

impl fmt::Debug for FakeReply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FakeReply")
    }
}

impl FakeReply {
    fn resolve(self, request: &Request) -> Result<Answer, Error> {
        match self.0 {
            Kind::Response(r) => Ok(Answer::Reply(r)),
            Kind::Failed => Ok(Answer::Failed),
            Kind::Callback(f) => f(request).resolve(request),
            Kind::Sequence(replies, when_empty) => {
                let next = lock(&replies).pop_front();
                let next = next.or_else(|| when_empty.map(|r| *r));
                next.ok_or_else(|| {
                    Error::invalid(format!("The fake sequence for {} has no answers left: add another `.push(...)` or `.when_empty(...)`", request.0.shown_url))
                })?
                .resolve(request)
            }
        }
    }
}

/// What can be an answer in [`Fake::with`]: a status (`503`), text, `json!`,
/// [`response()`], [`sequence()`], [`failed_connection()`] or a closure.
#[diagnostic::on_unimplemented(
    message = "`{Self}` can't be a fake answer",
    note = "use a status like `503`, text, `json!(...)`, `client::response()`, `client::sequence()`, `client::failed_connection()`, or a closure `|request: &Request| ...` that returns one of these"
)]
pub trait IntoFakeReply {
    /// The answer.
    fn into_fake_reply(self) -> FakeReply;
}

impl IntoFakeReply for FakeReply {
    fn into_fake_reply(self) -> FakeReply {
        self
    }
}
impl IntoFakeReply for FakeResponse {
    fn into_fake_reply(self) -> FakeReply {
        FakeReply(Kind::Response(self))
    }
}
impl IntoFakeReply for u16 {
    #[track_caller]
    fn into_fake_reply(self) -> FakeReply {
        response().status(self).into_fake_reply()
    }
}
impl IntoFakeReply for StatusCode {
    fn into_fake_reply(self) -> FakeReply {
        self.as_u16().into_fake_reply()
    }
}
impl IntoFakeReply for &str {
    fn into_fake_reply(self) -> FakeReply {
        self.to_string().into_fake_reply()
    }
}
impl IntoFakeReply for String {
    fn into_fake_reply(self) -> FakeReply {
        response().body(self).into_fake_reply()
    }
}
impl IntoFakeReply for Value {
    fn into_fake_reply(self) -> FakeReply {
        response().json(self).into_fake_reply()
    }
}
impl<F, R> IntoFakeReply for F
where
    F: Fn(&Request) -> R + Send + Sync + 'static,
    R: IntoFakeReply,
{
    fn into_fake_reply(self) -> FakeReply {
        FakeReply(Kind::Callback(Arc::new(move |request| self(request).into_fake_reply())))
    }
}

/// A fake answer: `client::response().status(201).json(json!({ "id": 1 }))`.
/// Without anything else it is an empty 200.
pub fn response() -> FakeResponse {
    FakeResponse { status: StatusCode::OK, headers: HeaderMap::new(), body: Bytes::new() }
}

/// A fake answer being put together, from [`response()`].
#[derive(Debug, Clone)]
pub struct FakeResponse {
    pub(crate) status: StatusCode,
    pub(crate) headers: HeaderMap,
    pub(crate) body: Bytes,
}

impl FakeResponse {
    /// Set the status.
    #[track_caller]
    pub fn status(mut self, status: u16) -> Self {
        self.status = StatusCode::from_u16(status).unwrap_or_else(|_| panic!("{status} is not an HTTP status"));
        self
    }
    /// Set a JSON body.
    #[track_caller]
    pub fn json(mut self, value: impl Serialize) -> Self {
        self.body = serde_json::to_vec(&value).unwrap_or_else(|e| panic!("the fake answer can't be sent as JSON: {e}")).into();
        self.headers.entry(http::header::CONTENT_TYPE).or_insert(HeaderValue::from_static("application/json"));
        self
    }
    /// Set a header, replacing an earlier value.
    #[track_caller]
    pub fn header(mut self, name: &str, value: &str) -> Self {
        match (HeaderName::from_bytes(name.as_bytes()), HeaderValue::from_str(value)) {
            (Ok(n), Ok(v)) => self.headers.insert(n, v),
            _ => panic!("{name:?}: {value:?} is not a valid header"),
        };
        self
    }
    /// Set the body.
    pub fn body(mut self, body: impl Into<Bytes>) -> Self {
        self.body = body.into();
        self
    }
}

/// A fake answer that is no answer: the server can't be reached.
pub fn failed_connection() -> FailedConnection {
    FailedConnection
}

/// A failing connection, from [`failed_connection()`].
#[derive(Debug, Clone, Copy)]
pub struct FailedConnection;

impl IntoFakeReply for FailedConnection {
    fn into_fake_reply(self) -> FakeReply {
        FakeReply(Kind::Failed)
    }
}

/// A different answer each time:
/// `client::sequence().push(client::failed_connection()).push(503).push(json!({ "ok": true }))`.
/// When all are used, requests fail, unless there is a
/// [`when_empty`](Sequence::when_empty).
pub fn sequence() -> Sequence {
    Sequence::default()
}

/// Answers given one after the other, from [`sequence()`].
#[derive(Debug, Clone, Default)]
pub struct Sequence {
    replies: VecDeque<FakeReply>,
    when_empty: Option<FakeReply>,
}

impl Sequence {
    /// Add the next answer.
    pub fn push(mut self, reply: impl IntoFakeReply) -> Self {
        self.replies.push_back(reply.into_fake_reply());
        self
    }
    /// The answer once all others are used.
    pub fn when_empty(mut self, reply: impl IntoFakeReply) -> Self {
        self.when_empty = Some(reply.into_fake_reply());
        self
    }
}

impl IntoFakeReply for Sequence {
    fn into_fake_reply(self) -> FakeReply {
        FakeReply(Kind::Sequence(Arc::new(Mutex::new(self.replies)), self.when_empty.map(Box::new)))
    }
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn patterns() {
        let url = "https://api.github.com/users/ann?page=2";
        for yes in ["api.github.com/*", "*", "github.com/*/ann", "users", "https://api.github.com/users/ann?page=2"] {
            assert!(matches(yes, url), "{yes}");
        }
        for no in ["example.com/*", "users/*/users", "github.com/ann"] {
            assert!(!matches(no, url), "{no}");
        }
    }
}
