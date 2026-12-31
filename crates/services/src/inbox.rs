//! Running the handlers of a service for the messages that arrive.

use crate::message::{Message, Reply};
use crate::service::{Compiled, Failed, Handlers};
use crate::transport::Transport;
use bytes::Bytes;
use chyabrung_core::error::ErrorReport;
use chyabrung_core::handler::Endpoint;
use chyabrung_core::{AppService, Body, Error, Request, Response, Result};
use http::{header, HeaderName, HeaderValue, Method, StatusCode};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{watch, Semaphore};
use tokio::time::Instant;

/// What a [`Transport`] gives incoming messages to.
#[derive(Clone)]
pub struct Inbox {
    inner: Arc<Inner>,
    stop: watch::Receiver<bool>,
}

struct Inner {
    handlers: Arc<Handlers>,
    app: AppService,
    questions: Vec<String>,
    events: Vec<String>,
    /// Places for questions and for events. An event may ask its own service.
    answering: Semaphore,
    handling: Semaphore,
    running: watch::Sender<usize>,
}

impl std::fmt::Debug for Inbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inbox")
            .field("service", &self.service())
            .field("questions", &self.inner.questions)
            .field("events", &self.inner.events)
            .finish_non_exhaustive()
    }
}

struct Running(Arc<Inner>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.running.send_modify(|n| *n -= 1);
    }
}

impl Inbox {
    pub(crate) fn new(handlers: Arc<Handlers>, app: AppService, stop: watch::Receiver<bool>) -> Self {
        let inner = Inner {
            questions: handlers.names(true),
            events: handlers.names(false),
            answering: Semaphore::new(handlers.at_once),
            handling: Semaphore::new(handlers.at_once),
            running: watch::Sender::new(0),
            handlers,
            app,
        };
        Self { inner: Arc::new(inner), stop }
    }

    /// The name of the service. Copies of an app with the same name must
    /// share the messages, and services with other names each get every event.
    pub fn service(&self) -> &str {
        &self.inner.handlers.service
    }

    /// The questions to receive, given to [`Inbox::answer`].
    pub fn questions(&self) -> &[String] {
        &self.inner.questions
    }

    /// The events to receive, given to [`Inbox::event`]. They may contain
    /// `*` (one word) and `**` (all that follow).
    pub fn events(&self) -> &[String] {
        &self.inner.events
    }

    /// How many messages of a kind are handled at the same time.
    pub fn at_once(&self) -> usize {
        self.inner.handlers.at_once
    }

    /// Handle a question.
    pub async fn answer(&self, message: Message) -> Reply {
        let _place = self.inner.answering.acquire().await;
        if message.expired() {
            tracing::warn!("`{}` arrived after its sender stopped waiting: is this service too busy, or its clock wrong?", message.name);
            return Reply::error(&Error::new(StatusCode::GATEWAY_TIMEOUT, "the question arrived too late"));
        }
        match self.inner.handlers.for_message(&message.name, true).next() {
            Some(handler) => reply(self.run(&handler.endpoint, request(&message)).await).await,
            None => Reply::error(&Error::not_found(format!("`{}` does not answer `{}`", self.service(), message.name))),
        }
    }

    /// Handle an event, with its retries. `false` means that the service
    /// stopped before it was done: leave it to be delivered again.
    pub async fn event(&self, message: Message) -> bool {
        let _place = self.inner.handling.acquire().await;
        let mut done = true;
        for handler in self.inner.handlers.for_message(&message.name, false) {
            done &= self.try_event(handler, &message).await;
        }
        done
    }

    async fn try_event(&self, handler: &Compiled, message: &Message) -> bool {
        let mut wait = self.inner.handlers.retry_after;
        for attempt in 1.. {
            let res = self.run(&handler.endpoint, request(message)).await;
            let status = res.status().as_u16();
            if status < 400 {
                return true;
            }
            let error = res.extensions().get::<ErrorReport>().map(|r| r.message.clone());
            let error = error.unwrap_or_else(|| format!("it answered {}", res.status()));
            // Data that was refused is refused again.
            if status < 500 || attempt >= handler.tries {
                tracing::error!(service = self.service(), id = message.id(), "gave up the event `{}` after {attempt} tries: {error}", message.name);
                self.failed(Failed { message: message.clone(), error, status, tries: attempt }).await;
                return true;
            }
            tracing::warn!(service = self.service(), id = message.id(), "the event `{}` failed (try {attempt} of {}): {error}", message.name, handler.tries);
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = self.stopped() => return false,
            }
            wait = (wait * 2).min(Duration::from_secs(60));
        }
        true
    }

    async fn failed(&self, failed: Failed) {
        let Some(handler) = &self.inner.handlers.failed else { return };
        let mut req = request(&failed.message);
        req.extensions_mut().insert(failed);
        let res = self.run(handler, req).await;
        if res.status().as_u16() >= 400 {
            tracing::error!(service = self.service(), "the `on_failed` handler failed too: {}", res.status());
        }
    }

    async fn run(&self, handler: &Endpoint, req: Request) -> Response {
        self.inner.app.handle(handler, req).await
    }

    /// Wait until a question could be handled at once.
    pub async fn ready_for_questions(&self) {
        let _ = self.inner.answering.acquire().await;
    }

    /// Wait until an event could be handled at once.
    pub async fn ready_for_events(&self) {
        let _ = self.inner.handling.acquire().await;
    }

    /// Run `fut` in the background. The app waits for it before it stops.
    pub fn spawn(&self, fut: impl Future<Output = ()> + Send + 'static) {
        self.inner.running.send_modify(|n| *n += 1);
        let running = Running(self.inner.clone());
        tokio::spawn(async move {
            let _running = running;
            fut.await;
        });
    }

    /// Resolves when the app is stopping: take no more messages.
    pub async fn stopped(&self) {
        let _ = self.stop.clone().wait_for(|stop| *stop).await;
    }

    /// Whether the app is stopping.
    pub fn is_stopped(&self) -> bool {
        *self.stop.borrow() || self.stop.has_changed().is_err()
    }

    /// Wait for everything started with [`Inbox::spawn`].
    pub async fn finish(&self) {
        let _ = self.inner.running.subscribe().wait_for(|n| *n == 0).await;
    }
}

/// Listen until the app stops, also when the connection is lost.
pub(crate) async fn listen(transport: Arc<dyn Transport>, inbox: Inbox) {
    tracing::info!(
        service = inbox.service(),
        questions = inbox.questions().len(),
        events = inbox.events().len(),
        "▐╳╳▌ listening for messages"
    );
    let mut wait = Duration::from_secs(1);
    while !inbox.is_stopped() {
        let started = Instant::now();
        let result = transport.listen(inbox.clone()).await;
        if inbox.is_stopped() {
            break;
        }
        if started.elapsed() > Duration::from_secs(60) {
            wait = Duration::from_secs(1);
        }
        let why = result.err().map_or_else(|| "the connection was closed".to_string(), |e| e.message().to_string());
        tracing::error!(service = inbox.service(), "no messages arrive: {why}. Trying again in {} s", wait.as_secs());
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = inbox.stopped() => {}
        }
        wait = (wait * 2).min(Duration::from_secs(30));
    }
    inbox.finish().await;
}

/// Headers that say something about a connection, not about a message.
const SKIPPED: &[HeaderName] =
    &[header::COOKIE, header::HOST, header::CONTENT_LENGTH, header::TRANSFER_ENCODING, header::CONNECTION, header::EXPECT];

/// The message as the request its handler gets.
pub(crate) fn request(message: &Message) -> Request {
    let mut req = Request::new(Body::from(message.data.clone()));
    *req.method_mut() = Method::POST;
    let path = percent_encoding::utf8_percent_encode(&message.name, percent_encoding::NON_ALPHANUMERIC);
    let path = format!("/{path}").replace("%2E", ".").replace("%2F", "/").replace("%5F", "_").replace("%2D", "-");
    if let Ok(uri) = path.parse() {
        *req.uri_mut() = uri;
    }
    req.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    for (key, value) in &message.headers {
        let Ok(key) = HeaderName::from_bytes(key.as_bytes()) else { continue };
        let Ok(value) = HeaderValue::from_str(value) else { continue };
        if !SKIPPED.contains(&key) {
            req.headers_mut().insert(key, value);
        }
    }
    req.extensions_mut().insert(message.clone());
    req
}

/// The response of a handler as the answer that travels back.
async fn reply(res: Response) -> Reply {
    let status = res.status().as_u16();
    if (300..400).contains(&status) {
        return Reply::error(&Error::internal("the handler answered a question with a redirect"));
    }
    let kind = res.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let json = kind.starts_with("application/json");
    let data: Result<Bytes, _> = res.into_body().to_bytes().await;
    let data = match data {
        Ok(data) => data,
        Err(e) => return Reply::error(&Error::internal(format!("the answer could not be made: {e}"))),
    };
    if status >= 400 && !json {
        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let text = String::from_utf8_lossy(&data);
        let text = if text.is_empty() { status.canonical_reason().unwrap_or("failed").into() } else { text };
        return Reply::error(&Error::new(status, text));
    }
    if data.is_empty() {
        return Reply::ok("null");
    }
    if json {
        return Reply { status, data };
    }
    match std::str::from_utf8(&data) {
        Ok(text) => Reply::ok(serde_json::Value::from(text).to_string()),
        Err(_) => Reply::error(&Error::internal("a question can be answered with data or text, not with a file")),
    }
}
