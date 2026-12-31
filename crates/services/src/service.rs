//! `Service`: the handlers of an app and how they are reached.

use crate::client::Services;
use crate::inbox::Inbox;
use crate::message::{check_name, has_wildcard, matches, overlaps, Message};
use crate::transport::Transport;
use chyabrung_core::extract::FromRequestParts;
use chyabrung_core::handler::{into_endpoint, Endpoint, Handler, MessageTest};
use chyabrung_core::middleware::{wrap, BoxMiddleware};
use chyabrung_core::prelude::{IntoResponse, Response};
use chyabrung_core::{App, Error, Middleware, Request, Result};
use http::request::Parts;
use std::sync::Arc;
use std::time::Duration;

/// This app as a service: its name, the messages it handles, and how it
/// reaches the others. Add it with [`ServiceApp::service`].
///
/// ```
/// # use chyabrung_core::prelude::*;
/// # use chyabrung_services::{Messages, Service, ServiceApp};
/// fn messages(messages: &mut Messages) {
///     messages.answer("orders.total", total);
///     messages.on("orders.paid", pack);
/// }
///
/// async fn total() -> Json<i64> { Json(12) }
/// async fn pack() {}
///
/// App::new().service(Service::new("orders", messages));
/// ```
#[must_use = "add it to the app: `App::new().service(...)`"]
pub struct Service {
    name: String,
    url: Option<String>,
    transport: Option<Arc<dyn Transport>>,
    messages: Messages,
    middleware: Vec<BoxMiddleware>,
    failed: Option<Endpoint>,
    at_once: usize,
    tries: u32,
    retry_after: Duration,
}

impl std::fmt::Debug for Service {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Service").field("name", &self.name).field("messages", &self.messages).finish_non_exhaustive()
    }
}

impl Service {
    /// A service with this name, and the messages it handles. Copies of an
    /// app with the same name share the work: each message goes to one of them.
    pub fn new(name: impl Into<String>, messages: impl FnOnce(&mut Messages)) -> Self {
        let mut list = Messages::default();
        messages(&mut list);
        Self {
            name: name.into(),
            url: None,
            transport: None,
            messages: list,
            middleware: Vec::new(),
            failed: None,
            at_once: 50,
            tries: 3,
            retry_after: Duration::from_secs(1),
        }
    }

    /// Only a connection, for sending messages. Choose it with
    /// `service::ask(...).via("stock")`; the first one an app adds is used
    /// when nothing is chosen.
    pub fn client(name: impl Into<String>) -> Self {
        Self::new(name, |_| {})
    }

    /// Where the messages travel, instead of `MESSAGES_URL` in `.env`.
    pub fn url(mut self, url: impl Into<String>) -> Self {
        self.url = Some(url.into());
        self
    }

    /// Send messages in a way of your own, or with gRPC. See [`Transport`].
    pub fn transport(mut self, transport: impl Transport) -> Self {
        self.transport = Some(Arc::new(transport));
        self
    }

    /// Run middleware for every message. The first added runs first.
    pub fn middleware<M: Middleware>(mut self, m: M) -> Self {
        self.middleware.push(Arc::new(m));
        self
    }

    /// How many questions, and how many events, are handled at the same time (50).
    pub fn at_once(mut self, count: usize) -> Self {
        self.at_once = count.max(1);
        self
    }

    /// How often an event is tried when its handler fails (3).
    pub fn tries(mut self, tries: u32) -> Self {
        self.tries = tries.max(1);
        self
    }

    /// The wait before the second try of an event (1 second). It doubles
    /// before every further try, up to a minute.
    pub fn retry_after(mut self, wait: Duration) -> Self {
        self.retry_after = wait;
        self
    }

    /// Call this handler with a [`Failed`] when an event was given up.
    pub fn on_failed<H: Handler<T>, T: 'static>(mut self, handler: H) -> Self {
        self.failed = Some(into_endpoint(handler));
        self
    }
}

/// The messages a service handles: `messages.answer(...)` and `messages.on(...)`.
#[derive(Default)]
pub struct Messages {
    prefix: String,
    list: Vec<Entry>,
}

struct Entry {
    name: String,
    question: bool,
    tries: Option<u32>,
    middleware: Vec<BoxMiddleware>,
    endpoint: Endpoint,
}

impl std::fmt::Debug for Messages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.list.iter().map(|e| &e.name)).finish()
    }
}

fn join(prefix: &str, name: &str) -> String {
    if prefix.is_empty() || prefix.ends_with(['.', '/']) {
        format!("{prefix}{name}")
    } else {
        format!("{prefix}.{name}")
    }
}

impl Messages {
    fn add(&mut self, name: &str, question: bool, endpoint: Endpoint) -> MessageOptions<'_> {
        let name = join(&self.prefix, name);
        let at = self.list.len();
        self.list.push(Entry { name, question, tries: None, middleware: Vec::new(), endpoint });
        MessageOptions { entry: &mut self.list[at] }
    }

    /// Answer a question that others send with `service::ask`. What the
    /// handler returns is the answer.
    pub fn answer<H: Handler<T>, T: 'static>(&mut self, name: &str, handler: H) -> MessageOptions<'_> {
        self.add(name, true, into_endpoint(handler))
    }

    /// Run a handler when something happened, sent with `service::emit`.
    /// `*` stands for one word and `**` for all that follow: `orders.*`.
    pub fn on<H: Handler<T>, T: 'static>(&mut self, name: &str, handler: H) -> MessageOptions<'_> {
        self.add(name, false, into_endpoint(handler))
    }

    /// Start a group whose names all begin with `prefix`:
    /// `messages.prefix("orders").group(|messages| ...)`.
    pub fn prefix(&mut self, prefix: &str) -> MessageGroup<'_> {
        MessageGroup { messages: self, prefix: String::new(), middleware: Vec::new() }.prefix(prefix)
    }

    /// Start a group that shares middleware:
    /// `messages.middleware(staff_only).group(|messages| ...)`.
    pub fn middleware<M: Middleware>(&mut self, m: M) -> MessageGroup<'_> {
        MessageGroup { messages: self, prefix: String::new(), middleware: Vec::new() }.middleware(m)
    }
}

/// Settings of one message.
pub struct MessageOptions<'a> {
    entry: &'a mut Entry,
}

impl std::fmt::Debug for MessageOptions<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MessageOptions").field("name", &self.entry.name).finish_non_exhaustive()
    }
}

impl MessageOptions<'_> {
    /// Run middleware for this message only.
    pub fn middleware<M: Middleware>(self, m: M) -> Self {
        self.entry.middleware.push(Arc::new(m));
        self
    }

    /// How often this event is tried when its handler fails.
    pub fn tries(self, tries: u32) -> Self {
        self.entry.tries = Some(tries.max(1));
        self
    }
}

/// Messages that share a prefix or middleware.
pub struct MessageGroup<'a> {
    messages: &'a mut Messages,
    prefix: String,
    middleware: Vec<BoxMiddleware>,
}

impl std::fmt::Debug for MessageGroup<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MessageGroup").field("prefix", &self.prefix).finish_non_exhaustive()
    }
}

impl MessageGroup<'_> {
    /// Put `prefix` in front of every name in the group.
    pub fn prefix(mut self, prefix: &str) -> Self {
        self.prefix = join(&self.prefix, prefix);
        self
    }

    /// Run middleware for every message in the group.
    pub fn middleware<M: Middleware>(mut self, m: M) -> Self {
        self.middleware.push(Arc::new(m));
        self
    }

    /// List the messages of the group.
    pub fn group(self, f: impl FnOnce(&mut Messages)) {
        let prefix = if self.prefix.is_empty() { self.messages.prefix.clone() } else { join(&self.messages.prefix, &self.prefix) };
        let mut child = Messages { prefix, list: Vec::new() };
        f(&mut child);
        for mut entry in child.list {
            entry.middleware.splice(0..0, self.middleware.iter().cloned());
            self.messages.list.push(entry);
        }
    }
}

/// An event that was given up, for [`Service::on_failed`].
#[derive(Debug, Clone)]
pub struct Failed {
    /// The event.
    pub message: Message,
    /// What went wrong the last time.
    pub error: String,
    /// The status of that error: `4xx` when the data was refused.
    pub status: u16,
    /// How often it was tried.
    pub tries: u32,
}

impl FromRequestParts for Failed {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        parts
            .extensions
            .get::<Failed>()
            .cloned()
            .ok_or_else(|| Error::internal("`Failed` works only in the handler of `Service::on_failed`"))
    }
}

/// One handler, with its middleware.
pub(crate) struct Compiled {
    pub(crate) name: String,
    pub(crate) question: bool,
    pub(crate) tries: u32,
    pub(crate) endpoint: Endpoint,
}

/// The handlers of a service, ready to run.
pub(crate) struct Handlers {
    pub(crate) service: String,
    pub(crate) list: Vec<Compiled>,
    pub(crate) failed: Option<Endpoint>,
    pub(crate) at_once: usize,
    pub(crate) retry_after: Duration,
}

impl Handlers {
    pub(crate) fn names(&self, question: bool) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for h in self.list.iter().filter(|h| h.question == question) {
            if !names.contains(&h.name) {
                names.push(h.name.clone());
            }
        }
        names
    }

    pub(crate) fn for_message<'a>(&'a self, name: &'a str, question: bool) -> impl Iterator<Item = &'a Compiled> {
        self.list.iter().filter(move |h| h.question == question && matches(&h.name, name))
    }

    fn check(&self) -> Result<()> {
        let fail = |text: String| Err(Error::internal(format!("service `{}`: {text}", self.service)));
        if self.service.is_empty() || !self.service.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return fail("use letters, digits, `-` and `_` in its name".into());
        }
        for h in &self.list {
            check_name(&h.name, !h.question)?;
        }
        for (i, a) in self.list.iter().enumerate() {
            for b in &self.list[i + 1..] {
                if a.question && b.question && overlaps(&a.name, &b.name) {
                    return fail(format!("`{}` has two handlers with `messages.answer`: a question has one answer", b.name));
                }
                if a.question != b.question && overlaps(&a.name, &b.name) {
                    return fail(format!("`{}` is both answered and listened to: give the question and the event names of their own", b.name));
                }
                let wild = has_wildcard(&a.name) || has_wildcard(&b.name);
                if !a.question && !b.question && a.name != b.name && wild && overlaps(&a.name, &b.name) {
                    return fail(format!("`{}` and `{}` cover the same events, so one could arrive twice: keep one of them", a.name, b.name));
                }
            }
        }
        Ok(())
    }
}

impl Service {
    fn split(self) -> (Connect, Handlers) {
        let Self { name, url, transport, messages, middleware, failed, at_once, tries, retry_after } = self;
        let list = messages
            .list
            .into_iter()
            .map(|entry| Compiled {
                tries: entry.tries.unwrap_or(tries),
                endpoint: wrap(middleware.iter().cloned().chain(entry.middleware).collect(), entry.endpoint),
                name: entry.name,
                question: entry.question,
            })
            .collect();
        (Connect { url, transport }, Handlers { service: name, list, failed, at_once, retry_after })
    }
}

pub(crate) struct Connect {
    pub(crate) url: Option<String>,
    pub(crate) transport: Option<Arc<dyn Transport>>,
}

/// Adds [`App::service`](ServiceApp::service).
pub trait ServiceApp {
    /// Exchange messages with other services. See [`Service`].
    fn service(self, service: Service) -> Self;
}

impl ServiceApp for App {
    fn service(self, service: Service) -> Self {
        let (connect, handlers) = service.split();
        let known = self.state_map().get::<Services>().cloned();
        let services = known.clone().unwrap_or_default();
        let checked = handlers.check().and_then(|()| services.add(&handlers.service, connect));
        let handlers = Arc::new(handlers);
        services.handlers(handlers.clone(), checked.as_ref().err().map(|e| e.message().to_string()));
        let app = if known.is_none() {
            let test = services.clone();
            let run = move |app, req: Request| -> futures_util::future::BoxFuture<'static, Response> {
                let services = test.clone();
                Box::pin(async move { answer_test(services, app, req).await })
            };
            self.state(services.clone()).state(MessageTest(Arc::new(run)))
        } else {
            self
        };
        app.on_listen(move |app, stop| {
            let transport = checked?;
            services.is_running();
            if handlers.list.is_empty() {
                return Ok(Box::pin(async {}));
            }
            let inbox = Inbox::new(handlers, app, stop);
            for name in inbox.questions().iter().chain(inbox.events()) {
                tracing::debug!(service = inbox.service(), "handles `{name}`");
            }
            transport.check(&inbox)?;
            Ok(Box::pin(crate::inbox::listen(transport, inbox)))
        })
    }
}

/// A message sent by `client.message(...)` in a test.
async fn answer_test(services: Services, app: chyabrung_core::AppService, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let name = parts.uri.path().trim_start_matches('/').to_string();
    let (all, problems) = services.all_handlers();
    if let Some(problem) = problems.first() {
        return Error::internal(problem.clone()).into_response();
    }
    let data = body.to_bytes().await.unwrap_or_default();
    let mut message = Message::received(&name, data);
    for (key, value) in &parts.headers {
        if let Ok(value) = value.to_str() {
            message.headers.insert(key.as_str().to_string(), value.to_string());
        }
    }
    let mut last = None;
    for question in [true, false] {
        for handler in all.iter().flat_map(|h| h.for_message(&name, question)) {
            let mut req = crate::inbox::request(&message);
            req.extensions_mut().extend(parts.extensions.clone());
            let res = app.handle(&handler.endpoint, req).await;
            if question || res.status().as_u16() >= 400 {
                return res;
            }
            last = Some(res);
        }
    }
    last.unwrap_or_else(|| Error::not_found(format!("no handler for the message `{name}`")).into_response())
}
