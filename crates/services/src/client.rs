//! Sending: `service::ask` and `service::emit`.

use crate::fake::FakeState;
use crate::memory::Memory;
use crate::message::{check_name, unix_ms, Message, EXPIRES, KEY};
use crate::service::{Connect, Handlers};
use crate::transport::{lock, Transport};
use chyabrung_core::extract::current_state;
use chyabrung_core::{config, Error, Result};
use futures_util::future::BoxFuture;
use http::StatusCode;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::future::IntoFuture;
use std::marker::PhantomData;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// How long `ask` waits for an answer, unless told otherwise.
const TIMEOUT: Duration = Duration::from_secs(10);

/// Ask another service something and wait for the answer.
///
/// ```no_run
/// # use chyabrung_core::prelude::*;
/// # use chyabrung_services as service;
/// # async fn run() -> Result<()> {
/// let total: i64 = service::ask("orders.total", data! { order: 7 }).await?;
/// # Ok(()) }
/// ```
///
/// Its errors arrive here: a `404` of the other service is a `404` with the
/// same message. If the other service fails, you get a `502`; if nobody
/// answers in 10 seconds, a `504`.
pub fn ask<T: DeserializeOwned>(name: impl Into<String>, data: impl Serialize) -> Ask<T> {
    Ask { out: Out::new(name, data), answer: PhantomData }
}

/// Tell the other services that something happened. Every service that
/// listens gets the event, and nobody waits for them.
///
/// ```no_run
/// # use chyabrung_core::prelude::*;
/// # use chyabrung_services as service;
/// # async fn run() -> Result<()> {
/// service::emit("orders.paid", data! { order: 7 }).await?;
/// # Ok(()) }
/// ```
pub fn emit(name: impl Into<String>, data: impl Serialize) -> Emit {
    Emit { out: Out::new(name, data) }
}

#[derive(Debug)]
struct Out {
    message: Result<Message>,
    via: Option<String>,
    timeout: Duration,
}

impl Out {
    fn new(name: impl Into<String>, data: impl Serialize) -> Self {
        let name = name.into();
        let message = check_name(&name, false).and_then(|()| Message::new(name, data));
        Self { message, via: None, timeout: TIMEOUT }
    }

    fn header(&mut self, name: &str, value: String) {
        if let Ok(message) = &mut self.message {
            message.headers.insert(name.to_ascii_lowercase(), value);
        }
    }
}

macro_rules! options {
    () => {
        /// Send an extra value along, such as `authorization`.
        pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
            self.out.header(name, value.into());
            self
        }

        /// Use the connection with this name, from `Service::client("stock")`.
        pub fn via(mut self, connection: impl Into<String>) -> Self {
            self.out.via = Some(connection.into());
            self
        }

        /// Give up after this time (10 seconds).
        pub fn timeout(mut self, timeout: Duration) -> Self {
            self.out.timeout = timeout;
            self
        }
    };
}

/// A question, sent when you `.await` it. From [`ask`].
#[must_use = "a question is sent when you `.await` it"]
#[derive(Debug)]
pub struct Ask<T> {
    out: Out,
    answer: PhantomData<fn() -> T>,
}

impl<T: DeserializeOwned> Ask<T> {
    options!();
}

/// An event, sent when you `.await` it. From [`emit`].
#[must_use = "an event is sent when you `.await` it"]
#[derive(Debug)]
pub struct Emit {
    out: Out,
}

impl Emit {
    options!();

    /// On Kafka, handle events with the same key one after another, in the
    /// order they were sent: `.key(order.id.to_string())`.
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.out.header(KEY, key.into());
        self
    }
}

impl<T: DeserializeOwned + 'static> IntoFuture for Ask<T> {
    type Output = Result<T>;
    type IntoFuture = BoxFuture<'static, Result<T>>;

    fn into_future(self) -> Self::IntoFuture {
        let Out { message, via, timeout } = self.out;
        Box::pin(async move {
            let mut message = message?;
            let name = message.name.clone();
            message.headers.insert(EXPIRES.into(), (unix_ms() + timeout.as_millis()).to_string());
            if let Some(fake) = FakeState::current() {
                return fake.ask(message)?.read(&name);
            }
            let transport = find(via.as_deref())?;
            match tokio::time::timeout(timeout, transport.ask(message)).await {
                Ok(reply) => reply?.read(&name),
                Err(_) => Err(Error::new(
                    StatusCode::GATEWAY_TIMEOUT,
                    format!("no answer to `{name}` in {timeout:?}: is a service running that answers it?"),
                )),
            }
        })
    }
}

impl IntoFuture for Emit {
    type Output = Result<()>;
    type IntoFuture = BoxFuture<'static, Result<()>>;

    fn into_future(self) -> Self::IntoFuture {
        let Out { message, via, timeout } = self.out;
        Box::pin(async move {
            let message = message?;
            let name = message.name.clone();
            if let Some(fake) = FakeState::current() {
                fake.emit(message);
                return Ok(());
            }
            let transport = find(via.as_deref())?;
            tokio::time::timeout(timeout, transport.emit(message))
                .await
                .unwrap_or_else(|_| Err(Error::unavailable(format!("`{name}` could not be sent in {timeout:?}: is the message server running?"))))
        })
    }
}

/// A connection and its name.
type Link = (String, Arc<dyn Transport>);

/// The connections and handlers of an app, kept in its state.
#[derive(Clone, Default)]
pub(crate) struct Services {
    links: Arc<Mutex<Vec<Link>>>,
    handlers: Arc<Mutex<Vec<Arc<Handlers>>>>,
    problems: Arc<Mutex<Vec<String>>>,
    memory: Memory,
}

/// The app that is served, for code without a request, such as a job.
static RUNNING: Mutex<Option<Services>> = Mutex::new(None);

impl Services {
    pub(crate) fn add(&self, name: &str, connect: Connect) -> Result<Arc<dyn Transport>> {
        let transport = match connect {
            Connect { transport: Some(transport), .. } => transport,
            Connect { url, .. } => match url.or_else(|| config::env_value("MESSAGES_URL")) {
                Some(url) => crate::url::connect(&url)?,
                None => Arc::new(self.memory.clone()),
            },
        };
        let mut links = lock(&self.links);
        if links.iter().any(|(n, _)| n == name) {
            return Err(Error::internal(format!("two services are called `{name}`: give each `.service(...)` a name of its own")));
        }
        links.push((name.to_string(), transport.clone()));
        Ok(transport)
    }

    pub(crate) fn handlers(&self, handlers: Arc<Handlers>, problem: Option<String>) {
        lock(&self.handlers).push(handlers);
        lock(&self.problems).extend(problem);
    }

    pub(crate) fn all_handlers(&self) -> (Vec<Arc<Handlers>>, Vec<String>) {
        (lock(&self.handlers).clone(), lock(&self.problems).clone())
    }

    pub(crate) fn is_running(&self) {
        *lock(&RUNNING) = Some(self.clone());
    }

    fn find(&self, via: Option<&str>) -> Option<Arc<dyn Transport>> {
        let links = lock(&self.links);
        match via {
            Some(name) => links.iter().find(|(n, _)| n == name),
            None => links.first(),
        }
        .map(|(_, t)| t.clone())
    }
}

fn find(via: Option<&str>) -> Result<Arc<dyn Transport>> {
    let services = current_state::<Services>().or_else(|| lock(&RUNNING).clone());
    if let Some(services) = &services {
        if let Some(transport) = services.find(via) {
            return Ok(transport);
        }
        if let Some(problem) = lock(&services.problems).first() {
            return Err(Error::internal(problem.clone()));
        }
    }
    if let Some(name) = via {
        return Err(Error::internal(format!("no connection is called `{name}`: add `.service(Service::client(\"{name}\"))` to your app")));
    }
    // An app that only sends needs no `Service`.
    static ONLY_SENDS: OnceLock<std::result::Result<Arc<dyn Transport>, String>> = OnceLock::new();
    ONLY_SENDS
        .get_or_init(|| match config::env_value("MESSAGES_URL") {
            Some(url) => crate::url::connect(&url).map_err(|e| e.message().to_string()),
            None => Ok(Arc::new(Memory::default())),
        })
        .clone()
        .map_err(Error::internal)
}
