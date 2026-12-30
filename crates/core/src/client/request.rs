use crate::client::body::{Attachment, Payload, Source};
use crate::client::settings::Transport;
use crate::client::{url, Client, Error, Response, StreamedResponse};
use base64::Engine;
use bytes::Bytes;
use futures_util::future::BoxFuture;
use http::header::{ACCEPT, AUTHORIZATION, COOKIE, PROXY_AUTHORIZATION};
use http::{HeaderMap, HeaderName, HeaderValue, Method};
use reqwest::Url;
use serde::Serialize;
use std::fmt::{self, Display};
use std::future::IntoFuture;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// How long to wait before each retry: always the same (any duration works
/// as a `Backoff`), or longer every time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Backoff {
    first: Duration,
    doubles: bool,
}

impl Backoff {
    /// Twice as long every time: `Backoff::exponential(100.milliseconds())`
    /// waits 100 ms, 200 ms, 400 ms, 800 ms...
    pub fn exponential(first: Duration) -> Self {
        Self { first, doubles: true }
    }

    /// The wait after failed attempt number `attempt` (from 1).
    pub(crate) fn after(self, attempt: u32) -> Duration {
        if self.doubles {
            self.first.saturating_mul(1u32.checked_shl(attempt - 1).unwrap_or(u32::MAX))
        } else {
            self.first
        }
    }
}

impl From<Duration> for Backoff {
    fn from(delay: Duration) -> Self {
        Self { first: delay, doubles: false }
    }
}

type RetryWhen = Arc<dyn Fn(&Error, u32) -> bool + Send + Sync>;

#[derive(Clone)]
pub(crate) struct Retry {
    pub(crate) attempts: u32,
    pub(crate) backoff: Backoff,
}

/// A request being put together. Await it to send it.
///
/// With a [`base_url`](Self::base_url) it is also a reusable starting point:
/// `github.get("/user").await?`.
#[derive(Clone)]
#[must_use = "a request is only sent when you `.await` it"]
pub struct PendingRequest {
    pub(crate) client: Option<Client>,
    pub(crate) method: Method,
    base_url: Option<String>,
    path: String,
    url_parameters: Vec<(String, String)>,
    query: Vec<(String, String)>,
    pub(crate) headers: HeaderMap,
    pub(crate) payload: Payload,
    pub(crate) attachments: Vec<(String, Attachment)>,
    pub(crate) timeout: Option<Duration>,
    pub(crate) total_timeout: Option<Duration>,
    pub(crate) retry: Option<Retry>,
    pub(crate) retry_when: Option<RetryWhen>,
    pub(crate) ensure_successful: bool,
    pub(crate) redact_url: bool,
    pub(crate) transport: Vec<Transport>,
    /// The first mistake made while building, reported when sending.
    pub(crate) mistake: Option<Error>,
}

macro_rules! verbs {
    ($($name:ident $method:ident),*) => {$(
        #[doc = concat!("A `", stringify!($method), "` request with these settings. The URL may be relative to the [`base_url`](Self::base_url).")]
        pub fn $name(&self, url: impl Into<String>) -> PendingRequest {
            PendingRequest { method: Method::$method, path: url.into(), ..self.clone() }
        }
    )*};
}

impl PendingRequest {
    pub(crate) fn new(client: Option<Client>) -> Self {
        Self {
            client,
            method: Method::GET,
            base_url: None,
            path: String::new(),
            url_parameters: Vec::new(),
            query: Vec::new(),
            headers: HeaderMap::new(),
            payload: Payload::Empty,
            attachments: Vec::new(),
            timeout: None,
            total_timeout: None,
            retry: None,
            retry_when: None,
            ensure_successful: false,
            redact_url: false,
            transport: Vec::new(),
            mistake: None,
        }
    }

    verbs! { get GET, post POST, put PUT, patch PATCH, delete DELETE, head HEAD }

    /// Remember the error of a step that can fail; `await` returns it.
    fn attempt<T>(&mut self, step: Result<T, Error>) -> Option<T> {
        step.map_err(|e| self.mistake.get_or_insert(e)).ok()
    }

    /// What relative URLs start with.
    pub fn base_url(mut self, url: impl Into<String>) -> Self {
        self.base_url = Some(url.into());
        self
    }

    /// Fill `{name}` in the URL. A value is always a single part of the
    /// path, whatever it contains, so it is safe with user input:
    ///
    /// ```
    /// # use chyabrung_core::client;
    /// let request = client::get("https://api.github.com/repos/{owner}/{repo}")
    ///     .url_parameters([("owner", "rust-lang"), ("repo", "rust")]);
    /// ```
    ///
    /// `{+name}` puts the value in as it is, for a whole address.
    pub fn url_parameters(mut self, values: impl Serialize) -> Self {
        if let Some(values) = self.attempt(url::fields(values)) {
            self.url_parameters.extend(values);
        }
        self
    }

    /// Add to the URL's query: pairs (`[("page", 2)]`), a `json!` object or
    /// a struct. `None` values are left out.
    pub fn query(mut self, values: impl Serialize) -> Self {
        if let Some(values) = self.attempt(url::fields(values)) {
            self.query.extend(values);
        }
        self
    }

    /// Send a value as JSON.
    pub fn json(mut self, value: impl Serialize) -> Self {
        let json = serde_json::to_vec(&value).map_err(|e| Error::invalid(format!("The value can't be sent as JSON: {e}")));
        if let Some(json) = self.attempt(json) {
            self.payload = Payload::Raw(Source::Data(json.into()), "application/json".into());
        }
        self
    }

    /// Send form fields: pairs, a `json!` object or a struct.
    pub fn form(mut self, values: impl Serialize) -> Self {
        if let Some(values) = self.attempt(url::fields(values)) {
            match &mut self.payload {
                Payload::Form(fields) => fields.extend(values),
                other => *other = Payload::Form(values),
            }
        }
        self
    }

    /// Send text or bytes: `.body("hello", "text/plain")`.
    pub fn body(mut self, data: impl Into<Bytes>, content_type: impl Into<String>) -> Self {
        self.payload = Payload::Raw(Source::Data(data.into()), content_type.into());
        self
    }

    /// Send a file from disk without loading it into memory.
    pub fn body_file(mut self, path: impl AsRef<Path>, content_type: impl Into<String>) -> Self {
        self.payload = Payload::Raw(Source::File(path.as_ref().to_path_buf()), content_type.into());
        self
    }

    /// Send a file in a form field, next to the fields of [`form`](Self::form):
    /// an [`Attachment`], or a file a visitor uploaded
    /// (`.attach("photo", &form.photo)`).
    pub fn attach(mut self, field: impl Into<String>, file: impl Into<Attachment>) -> Self {
        self.attachments.push((field.into(), file.into()));
        self
    }

    /// Set a header, replacing an earlier value.
    pub fn header(mut self, name: impl AsRef<str>, value: impl Display) -> Self {
        let name = name.as_ref();
        let header = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| Error::invalid(format!("`{}` is not a valid header name", name.escape_debug())))
            .and_then(|n| {
                // The value may be a secret: don't show it.
                let v = HeaderValue::from_str(&value.to_string());
                v.map(|v| (n, v)).map_err(|_| Error::invalid(format!("The value of the header `{name}` has a line break or another character that is not allowed")))
            });
        if let Some((name, mut value)) = self.attempt(header) {
            value.set_sensitive([AUTHORIZATION, PROXY_AUTHORIZATION, COOKIE].contains(&name));
            self.headers.insert(name, value);
        }
        self
    }

    /// Set several headers: `.headers([("x-tenant", "acme"), ("x-plan", "pro")])`.
    pub fn headers<N: AsRef<str>, V: Display>(self, headers: impl IntoIterator<Item = (N, V)>) -> Self {
        headers.into_iter().fold(self, |request, (name, value)| request.header(name, value))
    }

    /// Set the `Accept` header.
    pub fn accept(self, mime_type: impl Display) -> Self {
        self.header(ACCEPT, mime_type)
    }

    /// Ask for JSON (`Accept: application/json`).
    pub fn accept_json(self) -> Self {
        self.accept("application/json")
    }

    /// Log in with a token (`Authorization: Bearer ...`).
    pub fn token(self, token: impl Display) -> Self {
        self.header(AUTHORIZATION, format_args!("Bearer {token}"))
    }

    /// Log in with a user name and password (`Authorization: Basic ...`).
    pub fn basic_auth(self, username: impl Display, password: impl Display) -> Self {
        let login = base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"));
        self.header(AUTHORIZATION, format_args!("Basic {login}"))
    }

    /// Show only the scheme and host of the URL in logs and errors, for
    /// addresses that contain a secret (such as webhooks).
    pub fn redact_url(mut self) -> Self {
        self.redact_url = true;
        self
    }

    /// How long to wait for the whole answer (30 seconds unless the client
    /// says otherwise). Each retry gets this time again; for a
    /// [`stream`](Self::stream) it applies to each piece.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// The most time for all attempts and the waits between them.
    pub fn total_timeout(mut self, timeout: Duration) -> Self {
        self.total_timeout = Some(timeout);
        self
    }

    /// Try up to `max_attempts` times, waiting `delay` in between, when the
    /// server can't be reached or the answer is not a 2xx. If the last
    /// attempt fails too, its error is returned.
    ///
    /// ```
    /// # use chyabrung_core::prelude::*;
    /// # use chyabrung_core::client::{self as client, Backoff};
    /// let request = client::get("https://api.example.com").retry(3, 100.milliseconds());
    /// let request = client::get("https://api.example.com").retry(5, Backoff::exponential(100.milliseconds()));
    /// ```
    ///
    /// A `Retry-After` header of a 429 or 503 answer is respected if that
    /// wait fits in the [`total_timeout`](Self::total_timeout), or in the
    /// [`timeout`](Self::timeout) without one; otherwise the error is
    /// returned at once.
    ///
    /// The server may have done its work before the connection broke, so
    /// retry only requests that may safely run twice.
    pub fn retry(mut self, max_attempts: u32, delay: impl Into<Backoff>) -> Self {
        self.retry = Some(Retry { attempts: max_attempts, backoff: delay.into() });
        self
    }

    /// Retry only when this returns true. It gets the error and the number
    /// of the failed attempt, from 1:
    /// `.retry_when(|error, _| matches!(error, Error::Connection(_)))`.
    pub fn retry_when(mut self, check: impl Fn(&Error, u32) -> bool + Send + Sync + 'static) -> Self {
        self.retry_when = Some(Arc::new(check));
        self
    }

    /// Return an [`Error::Status`] for an answer that is not a 2xx.
    pub fn ensure_successful(mut self) -> Self {
        self.ensure_successful = true;
        self
    }

    /// Set transport options for this request (see
    /// [`Client::configure_transport`]). It then shares no connections with
    /// other requests; for more than one request, make a [`Client`].
    pub fn configure_transport(
        mut self,
        configure: impl Fn(reqwest::ClientBuilder) -> reqwest::ClientBuilder + Send + Sync + 'static,
    ) -> Self {
        self.transport.push(Arc::new(configure));
        self
    }

    /// The complete URL, with parameters and query.
    pub fn url(&self) -> Result<Url, Error> {
        let mut url = url::parse(&url::expand(&url::join(self.base_url.as_deref(), &self.path), &self.url_parameters)?)?;
        if !self.query.is_empty() {
            url.query_pairs_mut().extend_pairs(&self.query);
        }
        Ok(url)
    }

    /// The request as a future, for places that don't take a request itself,
    /// such as `stream.buffered(5)`.
    pub fn send(self) -> BoxFuture<'static, Result<Response, Error>> {
        Box::pin(crate::client::send::buffered(self))
    }

    /// Send, and return as soon as the headers arrive. The body is then read
    /// piece by piece, without holding all of it in memory.
    pub async fn stream(self) -> Result<StreamedResponse, Error> {
        crate::client::send::streamed(self).await
    }
}

impl IntoFuture for PendingRequest {
    type Output = Result<Response, Error>;
    type IntoFuture = BoxFuture<'static, Self::Output>;
    fn into_future(self) -> Self::IntoFuture {
        self.send()
    }
}

impl fmt::Debug for PendingRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let url = self.url().map(|u| url::shown(&u, self.redact_url)).unwrap_or_else(|_| "(not valid)".into());
        let mut d = f.debug_struct("PendingRequest");
        d.field("method", &self.method).field("url", &url).field("headers", &self.headers).finish_non_exhaustive()
    }
}
