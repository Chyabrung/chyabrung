//! How messages travel.

use crate::inbox::Inbox;
use crate::message::{Message, Reply};
use chyabrung_core::{Error, Result};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::oneshot;

/// A way for messages to travel. Redis, NATS, MQTT, RabbitMQ and Kafka
/// are built in, and gRPC is in `chyabrung-grpc`; write your own for anything else, and use it with
/// [`Service::transport`](crate::Service::transport).
///
/// ```
/// use chyabrung_core::prelude::*;
/// use chyabrung_services::{Inbox, Message, Reply, Transport};
/// use async_trait::async_trait;
///
/// struct Printer;
///
/// #[async_trait]
/// impl Transport for Printer {
///     async fn emit(&self, message: Message) -> Result<()> {
///         println!("{}: {}", message.name, String::from_utf8_lossy(&message.data));
///         Ok(())
///     }
///
///     async fn ask(&self, message: Message) -> Result<Reply> {
///         Err(Error::unavailable(format!("a printer can't answer `{}`", message.name)))
///     }
///
///     async fn listen(&self, inbox: Inbox) -> Result<()> {
///         inbox.stopped().await;
///         Ok(())
///     }
/// }
/// ```
#[async_trait::async_trait]
pub trait Transport: Send + Sync + 'static {
    /// Send an event. Return when it is safely handed over.
    async fn emit(&self, message: Message) -> Result<()>;

    /// Send a question and wait for the answer. The framework stops waiting
    /// for you, by dropping the future.
    async fn ask(&self, message: Message) -> Result<Reply>;

    /// Give incoming messages to `inbox` until [`Inbox::stopped`]. Return an
    /// error when the connection is lost: you are called again after a while.
    async fn listen(&self, inbox: Inbox) -> Result<()>;

    /// Refuse to start, for example because of a name that can't be used.
    fn check(&self, inbox: &Inbox) -> Result<()> {
        let _ = inbox;
        Ok(())
    }
}

#[cfg(any(feature = "redis", feature = "nats", feature = "rabbitmq", feature = "kafka"))]
/// A transport that connects when it is first used.
#[async_trait::async_trait]
pub(crate) trait Connects: Transport {
    /// Connect, unless that is done already, so that `name` can be sent, and
    /// for a question its answer received.
    async fn connect(&self, name: &str, question: bool) -> Result<()>;
}

#[cfg(any(feature = "redis", feature = "nats", feature = "rabbitmq", feature = "kafka"))]
/// Connects in a task of its own. A sender that stops waiting would otherwise
/// cut the connection off halfway, and each try would start from the beginning.
pub(crate) struct Steady<T>(pub(crate) Arc<T>);

#[cfg(any(feature = "redis", feature = "nats", feature = "rabbitmq", feature = "kafka"))]
impl<T: Connects> Steady<T> {
    async fn connected(&self, message: &Message, question: bool) -> Result<()> {
        let (transport, name) = (self.0.clone(), message.name.clone());
        let connecting = tokio::spawn(async move { transport.connect(&name, question).await });
        connecting.await.unwrap_or_else(|e| Err(crate::url::failed("can't connect to the message server", e)))
    }
}

#[cfg(any(feature = "redis", feature = "nats", feature = "rabbitmq", feature = "kafka"))]
#[async_trait::async_trait]
impl<T: Connects> Transport for Steady<T> {
    async fn emit(&self, message: Message) -> Result<()> {
        self.connected(&message, false).await?;
        self.0.emit(message).await
    }

    async fn ask(&self, message: Message) -> Result<Reply> {
        self.connected(&message, true).await?;
        self.0.ask(message).await
    }

    async fn listen(&self, inbox: Inbox) -> Result<()> {
        self.0.listen(inbox).await
    }

    fn check(&self, inbox: &Inbox) -> Result<()> {
        self.0.check(inbox)
    }
}

/// The error for a transport that needs exact names.
#[cfg(any(feature = "redis", feature = "kafka"))]
pub(crate) fn refuse_wildcards(inbox: &Inbox, what: &str) -> Result<()> {
    match inbox.events().iter().find(|name| crate::message::has_wildcard(name)) {
        Some(name) => Err(Error::internal(format!("{what} has no `*` in names: replace `{name}` with one `messages.on` for each event"))),
        None => Ok(()),
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Questions that wait for their answer, by id.
#[derive(Clone, Default)]
pub(crate) struct Waiting(Arc<Mutex<HashMap<String, oneshot::Sender<Reply>>>>);

/// The place of one question. Dropping it forgets the question.
pub(crate) struct Answer {
    id: String,
    waiting: Waiting,
    reply: oneshot::Receiver<Reply>,
}

#[allow(dead_code)]
impl Waiting {
    pub(crate) fn add(&self, id: &str) -> Answer {
        let (tx, reply) = oneshot::channel();
        lock(&self.0).insert(id.to_string(), tx);
        Answer { id: id.to_string(), waiting: self.clone(), reply }
    }

    /// Give the answer to the question it belongs to, if somebody still waits.
    pub(crate) fn resolve(&self, id: &str, reply: Reply) {
        if let Some(tx) = lock(&self.0).remove(id) {
            let _ = tx.send(reply);
        }
    }

    /// Nobody will answer the open questions any more.
    pub(crate) fn clear(&self) {
        lock(&self.0).clear();
    }
}

#[allow(dead_code)]
impl Answer {
    pub(crate) async fn wait(mut self) -> Result<Reply> {
        (&mut self.reply).await.map_err(|_| Error::unavailable("the connection was lost before the answer arrived"))
    }
}

impl Drop for Answer {
    fn drop(&mut self) {
        lock(&self.waiting.0).remove(&self.id);
    }
}
