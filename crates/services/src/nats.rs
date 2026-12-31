//! Messages over NATS.

use crate::inbox::Inbox;
use crate::message::{Message, Reply};
use crate::transport::{Connects, Transport};
use crate::url::failed;
use async_nats::{Client, ConnectOptions, HeaderMap, RequestErrorKind, Subscriber};
use chyabrung_core::{Error, Result};
use futures_util::stream::{select_all, StreamExt};
use std::time::Duration;
use tokio::sync::OnceCell;

/// The header with the status of an answer.
const STATUS: &str = "status";

pub(crate) struct Nats {
    url: String,
    client: OnceCell<Client>,
}

/// `orders/*` and `orders.**` as NATS writes them.
fn subject(name: &str) -> String {
    name.replace('/', ".").replace("**", ">")
}

fn read(message: &async_nats::Message) -> Message {
    let mut read = Message::received(message.subject.as_str(), message.payload.clone());
    for (key, values) in message.headers.iter().flat_map(HeaderMap::iter) {
        if let Some(value) = values.first() {
            let name: &str = key.as_ref();
            read.headers.insert(name.to_ascii_lowercase(), value.to_string());
        }
    }
    read
}

fn headers(message: &Message) -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    for (key, value) in &message.headers {
        if value.contains(['\r', '\n']) || !key.bytes().all(|b| b.is_ascii_graphic() && b != b':') {
            return Err(Error::internal(format!("the header `{key}` of `{}` can't be sent: use one line of text", message.name)));
        }
        headers.insert(key.as_str(), value.as_str());
    }
    Ok(headers)
}

impl Nats {
    pub(crate) fn new(url: &str) -> Result<Self> {
        Ok(Self { url: url.into(), client: OnceCell::new() })
    }

    async fn client(&self) -> Result<&Client> {
        self.client
            .get_or_try_init(|| async {
                crate::url::tls();
                let mut options = ConnectOptions::new().name("chyabrung").connection_timeout(Duration::from_secs(5)).request_timeout(None);
                options = options.event_callback(|event| async move { tracing::debug!("NATS: {event}") });
                let servers: Vec<String> = self.url.split(',').map(|s| s.trim().to_string()).collect();
                options.connect(servers).await.map_err(|e| failed("can't connect to NATS", e))
            })
            .await
    }

    async fn questions(client: Client, inbox: Inbox) -> Result<()> {
        let Some(mut all) = subscribe(&client, &inbox, inbox.questions()).await? else { return Ok(()) };
        while let Some(message) = next(&mut all, &inbox).await? {
            inbox.ready_for_questions().await;
            let (to, client) = (inbox.clone(), client.clone());
            inbox.spawn(async move {
                let answer = to.answer(read(&message)).await;
                let Some(back) = message.reply else { return };
                let mut headers = HeaderMap::new();
                headers.insert(STATUS, answer.status.to_string());
                if let Err(e) = client.publish_with_headers(back, headers, answer.data).await {
                    tracing::error!("the answer to `{}` could not be sent: {e}", message.subject);
                }
            });
        }
        Ok(())
    }

    async fn events(client: Client, inbox: Inbox) -> Result<()> {
        let Some(mut all) = subscribe(&client, &inbox, inbox.events()).await? else { return Ok(()) };
        while let Some(message) = next(&mut all, &inbox).await? {
            inbox.ready_for_events().await;
            let to = inbox.clone();
            inbox.spawn(async move {
                to.event(read(&message)).await;
            });
        }
        Ok(())
    }
}

type Subscribers = futures_util::stream::SelectAll<Subscriber>;

/// `None` when there is nothing to listen to.
async fn subscribe(client: &Client, inbox: &Inbox, names: &[String]) -> Result<Option<Subscribers>> {
    if names.is_empty() {
        return Ok(None);
    }
    let mut all = Vec::new();
    for name in names {
        let subscriber = client.queue_subscribe(subject(name), inbox.service().to_string()).await;
        all.push(subscriber.map_err(|e| failed(&format!("can't listen to `{name}`"), e))?);
    }
    client.flush().await.map_err(|e| failed("can't listen", e))?;
    Ok(Some(select_all(all)))
}

/// The next message. When the app stops, those that already arrived, then `None`.
async fn next(all: &mut Subscribers, inbox: &Inbox) -> Result<Option<async_nats::Message>> {
    if !inbox.is_stopped() {
        tokio::select! {
            message = all.next() => {
                return message.map(Some).ok_or_else(|| Error::unavailable("NATS closed the connection"));
            }
            () = inbox.stopped() => {}
        }
        for subscriber in all.iter_mut() {
            let _ = subscriber.drain().await;
        }
    }
    Ok(tokio::time::timeout(Duration::from_secs(2), all.next()).await.ok().flatten())
}

#[async_trait::async_trait]
impl Connects for Nats {
    async fn connect(&self, _name: &str, _question: bool) -> Result<()> {
        self.client().await.map(|_| ())
    }
}

#[async_trait::async_trait]
impl Transport for Nats {
    async fn emit(&self, message: Message) -> Result<()> {
        let client = self.client().await?;
        let fail = |e: &dyn std::fmt::Display| failed(&format!("`{}` could not be sent", message.name), e);
        client
            .publish_with_headers(subject(&message.name), headers(&message)?, message.data.clone())
            .await
            .map_err(|e| fail(&e))?;
        client.flush().await.map_err(|e| fail(&e))
    }

    async fn ask(&self, message: Message) -> Result<Reply> {
        let client = self.client().await?;
        let answer = client.request_with_headers(subject(&message.name), headers(&message)?, message.data.clone()).await;
        let answer = answer.map_err(|e| match e.kind() {
            RequestErrorKind::NoResponders => Error::unavailable(format!("no running service answers `{}`", message.name)),
            _ => failed(&format!("`{}` could not be asked", message.name), e),
        })?;
        let status = answer.headers.as_ref().and_then(|h| h.get(STATUS)).and_then(|s| s.as_str().parse().ok());
        Ok(Reply { status: status.unwrap_or(200), data: answer.payload })
    }

    async fn listen(&self, inbox: Inbox) -> Result<()> {
        let client = self.client().await?;
        tokio::try_join!(Self::questions(client.clone(), inbox.clone()), Self::events(client.clone(), inbox.clone()))?;
        inbox.finish().await;
        let _ = client.flush().await;
        Ok(())
    }
}
