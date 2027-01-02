//! Messages over MQTT 5.

use crate::inbox::Inbox;
use crate::message::{matches, Message, Reply};
use crate::transport::{lock, Transport};
use chyabrung_core::Result;
use chyabrung_mqtt::{Client, Messages, Options};
use std::future::IntoFuture;
use std::sync::Mutex;
use std::time::Duration;

const STATUS: &str = "status";
const JSON: &str = "application/json";
/// The largest message, in bytes.
const LARGEST: u32 = 8 * 1024 * 1024;
/// Longer than anybody waits: whoever asks stops waiting by itself.
const LONG: Duration = Duration::from_secs(60 * 60);

/// `orders.*` and `sensors/**` as MQTT writes them.
fn topic(name: &str) -> String {
    name.replace('.', "/").replace("**", "#").replace('*', "+")
}

fn read(got: &chyabrung_mqtt::Message) -> Message {
    let mut message = Message::received(got.topic.clone(), got.data.clone());
    for (key, value) in &got.properties.user {
        message.headers.insert(key.to_ascii_lowercase(), value.clone());
    }
    message
}

/// Whether an answer may go there. A sender could name a topic that this
/// service listens to, and have it talk to itself without an end.
fn may_answer(inbox: &Inbox, to: &str) -> bool {
    !to.starts_with('$') && !inbox.questions().iter().chain(inbox.events()).any(|name| matches(name, to))
}

pub(crate) struct Mqtt {
    url: String,
    /// The connection for sending.
    sender: Mutex<Option<Client>>,
}

impl Mqtt {
    pub(crate) fn new(url: &str) -> Result<Self> {
        let mqtt = Self { url: url.to_string(), sender: Mutex::new(None) };
        mqtt.options().check()?;
        Ok(mqtt)
    }

    fn options(&self) -> Options {
        Client::options(&self.url).max_packet_size(LARGEST).timeout(Duration::from_secs(5))
    }

    async fn sender(&self) -> Result<Client> {
        let client = {
            let mut sender = lock(&self.sender);
            match &*sender {
                Some(client) if !client.has_ended() => client.clone(),
                _ => sender.insert(self.options().start()?).clone(),
            }
        };
        client.ready().await?;
        Ok(client)
    }
}

async fn questions(client: &Client, inbox: &Inbox) -> Result<()> {
    let all = subscribe(client, inbox, inbox.questions()).await?;
    let each = all.into_iter().map(|messages| {
        each(inbox, messages, |message, receipt| {
            let (to, client) = (inbox.clone(), client.clone());
            inbox.spawn(async move {
                let reply = to.answer(read(&message)).await;
                match message.properties.response_topic.as_deref() {
                    Some(back) if may_answer(&to, back) => {
                        let answer = client.answer(&message, reply.data).content_type(JSON).property(STATUS, reply.status.to_string());
                        if let Err(e) = answer.await {
                            tracing::error!("an answer could not be sent: {}", e.message());
                        }
                    }
                    Some(back) => tracing::warn!("`{}` is not answered: `{back}` is no topic for answers", message.topic),
                    None => {}
                }
                drop(receipt);
            });
        })
    });
    futures_util::future::join_all(each).await;
    Ok(())
}

async fn events(client: &Client, inbox: &Inbox) -> Result<()> {
    let all = subscribe(client, inbox, inbox.events()).await?;
    let each = all.into_iter().map(|messages| {
        each(inbox, messages, |message, receipt| {
            // A question is handled as one, also when an event has a name like `orders.*`.
            if inbox.questions().iter().any(|name| matches(name, &message.topic)) {
                return;
            }
            let to = inbox.clone();
            inbox.spawn(async move {
                if !to.event(read(&message)).await {
                    // Not confirmed: the server still has it.
                    std::mem::forget(receipt);
                }
            });
        })
    });
    futures_util::future::join_all(each).await;
    Ok(())
}

async fn subscribe(client: &Client, inbox: &Inbox, names: &[String]) -> Result<Vec<Messages>> {
    let all = names.iter().map(|name| client.subscribe(topic(name)).group(inbox.service()).into_future());
    futures_util::future::try_join_all(all).await
}

/// Until the app stops, and then those that are on their way.
async fn each(inbox: &Inbox, mut messages: Messages, handle: impl Fn(chyabrung_mqtt::Message, chyabrung_mqtt::Receipt)) {
    loop {
        tokio::select! {
            next = messages.next_with_receipt() => match next {
                Some((message, receipt)) => handle(message, receipt),
                None => return,
            },
            () = inbox.stopped() => break,
        }
    }
    messages.unsubscribe();
    let last = async {
        while let Some((message, receipt)) = messages.next_with_receipt().await {
            handle(message, receipt);
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(5), last).await;
}

#[async_trait::async_trait]
impl Transport for Mqtt {
    async fn emit(&self, message: Message) -> Result<()> {
        let client = self.sender().await?;
        let mut publish = client.publish(topic(&message.name), message.data).content_type(JSON);
        for (key, value) in message.headers {
            publish = publish.property(key, value);
        }
        publish.await.map(|_| ())
    }

    async fn ask(&self, message: Message) -> Result<Reply> {
        let client = self.sender().await?;
        let mut ask = client.ask(topic(&message.name), message.data).content_type(JSON).timeout(LONG);
        for (key, value) in message.headers {
            ask = ask.property(key, value);
        }
        let answer = ask.await?;
        let status = answer.property(STATUS).and_then(|status| status.parse().ok());
        Ok(Reply { status: status.unwrap_or(200), data: answer.data })
    }

    async fn listen(&self, inbox: Inbox) -> Result<()> {
        // No more arrive than can be handled. An event may ask its own service,
        // so events must not take the places of questions.
        let most = u16::try_from(inbox.at_once()).unwrap_or(u16::MAX);
        let (asked, told) = tokio::try_join!(self.options().receive_maximum(most).connect(), self.options().receive_maximum(most).connect())?;
        let result = tokio::try_join!(questions(&asked, &inbox), events(&told, &inbox));
        if result.is_ok() {
            inbox.finish().await;
        }
        tokio::join!(asked.disconnect(), told.disconnect());
        result.map(|_| ())
    }
}
