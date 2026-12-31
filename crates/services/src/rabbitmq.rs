//! Messages over RabbitMQ.

use crate::inbox::Inbox;
use crate::message::{unix_ms, Message, Reply, EXPIRES};
use crate::transport::{Connects, Transport, Waiting};
use crate::url::failed;
use chyabrung_core::{Error, Result};
use futures_util::StreamExt;
use lapin::message::Delivery;
use lapin::options::{
    BasicAckOptions, BasicCancelOptions, BasicConsumeOptions, BasicNackOptions, BasicPublishOptions, BasicQosOptions, ConfirmSelectOptions,
    ExchangeDeclareOptions, QueueBindOptions, QueueDeclareOptions,
};
use lapin::types::{AMQPValue, FieldTable, LongString, ShortString};
use lapin::{BasicProperties, Channel, Confirmation, Connection, ConnectionProperties, Consumer, ExchangeKind};
use std::time::Duration;
use tokio::sync::Mutex;

/// The exchange that all events go through.
const EVENTS: &str = "chy.events";
/// The place where RabbitMQ gives a connection its answers.
const ANSWERS: &str = "amq.rabbitmq.reply-to";
const STATUS: &str = "status";

fn error(e: lapin::Error) -> Error {
    failed("RabbitMQ", e)
}

/// `orders/*` and `orders.**` as RabbitMQ writes them.
fn routing_key(name: &str) -> String {
    name.replace('/', ".").replace("**", "#")
}

fn short(text: &str) -> ShortString {
    text.into()
}

fn text(value: &AMQPValue) -> Option<String> {
    match value {
        AMQPValue::LongString(v) => Some(String::from_utf8_lossy(v.as_bytes()).into_owned()),
        AMQPValue::ShortString(v) => Some(v.to_string()),
        AMQPValue::Boolean(v) => Some(v.to_string()),
        AMQPValue::ShortShortInt(v) => Some(v.to_string()),
        AMQPValue::ShortShortUInt(v) => Some(v.to_string()),
        AMQPValue::ShortInt(v) => Some(v.to_string()),
        AMQPValue::ShortUInt(v) => Some(v.to_string()),
        AMQPValue::LongInt(v) => Some(v.to_string()),
        AMQPValue::LongUInt(v) => Some(v.to_string()),
        AMQPValue::LongLongInt(v) => Some(v.to_string()),
        _ => None,
    }
}

fn properties(headers: impl IntoIterator<Item = (String, String)>) -> BasicProperties {
    let mut table = FieldTable::default();
    for (key, value) in headers {
        table.insert(key.into(), AMQPValue::LongString(LongString::from(value)));
    }
    BasicProperties::default().with_content_type(short("application/json")).with_headers(table)
}

fn read(name: String, delivery: &Delivery) -> Message {
    let mut message = Message::received(name, delivery.data.clone());
    for (key, value) in delivery.properties.headers().iter().flat_map(|h| h.inner()) {
        if let Some(value) = text(value) {
            message.headers.insert(key.as_str().to_ascii_lowercase(), value);
        }
    }
    message
}

/// A connection for sending, with a channel for each kind.
struct Sender {
    connection: Connection,
    events: Channel,
    questions: Channel,
    /// Of this connection only: when it is lost, so are its answers.
    waiting: Waiting,
}

pub(crate) struct RabbitMq {
    url: String,
    sender: Mutex<Option<Sender>>,
}

async fn declare_events(channel: &Channel) -> Result<()> {
    let options = ExchangeDeclareOptions { durable: true, ..Default::default() };
    channel.exchange_declare(short(EVENTS), ExchangeKind::Topic, options, FieldTable::default()).await.map_err(error)
}

impl RabbitMq {
    pub(crate) fn new(url: &str) -> Result<Self> {
        Ok(Self { url: url.into(), sender: Mutex::new(None) })
    }

    async fn connect(&self) -> Result<Connection> {
        crate::url::tls();
        let options = ConnectionProperties::default().with_connection_name("chyabrung".into());
        match tokio::time::timeout(Duration::from_secs(10), Connection::connect(&self.url, options)).await {
            Ok(connected) => connected.map_err(|e| failed("can't connect to RabbitMQ", e)),
            Err(_) => Err(Error::unavailable("RabbitMQ did not answer in 10 seconds")),
        }
    }

    /// The channel for events, connected again if needed, then the one for
    /// questions and those that wait for an answer.
    async fn channels(&self) -> Result<(Channel, Channel, Waiting)> {
        let mut sender = self.sender.lock().await;
        if let Some(s) = sender.as_ref() {
            if s.connection.status().connected() && s.events.status().connected() && s.questions.status().connected() {
                return Ok((s.events.clone(), s.questions.clone(), s.waiting.clone()));
            }
        }
        let connection = self.connect().await?;
        let events = connection.create_channel().await.map_err(error)?;
        declare_events(&events).await?;
        events.confirm_select(ConfirmSelectOptions::default()).await.map_err(error)?;
        let questions = connection.create_channel().await.map_err(error)?;
        questions.confirm_select(ConfirmSelectOptions::default()).await.map_err(error)?;
        let options = BasicConsumeOptions { no_ack: true, ..Default::default() };
        let mut answers = questions.basic_consume(short(ANSWERS), short(""), options, FieldTable::default()).await.map_err(error)?;
        let waiting = Waiting::default();
        let open = waiting.clone();
        tokio::spawn(async move {
            while let Some(Ok(answer)) = answers.next().await {
                let Some(id) = answer.properties.correlation_id().as_ref().map(ToString::to_string) else { continue };
                let status = answer.properties.headers().as_ref().and_then(|h| h.inner().get(STATUS)).and_then(text);
                let status = status.and_then(|s| s.parse().ok()).unwrap_or(200);
                open.resolve(&id, Reply { status, data: answer.data.into() });
            }
            open.clear();
        });
        *sender = Some(Sender { connection, events: events.clone(), questions: questions.clone(), waiting: waiting.clone() });
        Ok((events, questions, waiting))
    }
}

/// Receive from `queue` until the app stops.
async fn consume(channel: &Channel, queue: &str) -> Result<Consumer> {
    channel.basic_consume(short(queue), short(""), BasicConsumeOptions::default(), FieldTable::default()).await.map_err(error)
}

async fn next(consumer: &mut Consumer, channel: &Channel, inbox: &Inbox) -> Result<Option<Delivery>> {
    if inbox.is_stopped() {
        return Ok(None);
    }
    tokio::select! {
        delivery = consumer.next() => match delivery {
            Some(delivery) => delivery.map(Some).map_err(error),
            None => Err(Error::unavailable("RabbitMQ closed the connection")),
        },
        () = inbox.stopped() => {
            let _ = channel.basic_cancel(consumer.tag(), BasicCancelOptions::default()).await;
            Ok(None)
        }
    }
}

async fn questions(channel: Channel, name: String, inbox: Inbox) -> Result<()> {
    let queue = routing_key(&name);
    channel.queue_declare(short(&queue), QueueDeclareOptions::durable(), FieldTable::default()).await.map_err(error)?;
    let mut consumer = consume(&channel, &queue).await?;
    while let Some(delivery) = next(&mut consumer, &channel, &inbox).await? {
        let (to, channel, name) = (inbox.clone(), channel.clone(), name.clone());
        inbox.spawn(async move {
            let reply = to.answer(read(name.clone(), &delivery)).await;
            if let Some(back) = delivery.properties.reply_to() {
                let mut properties = properties([(STATUS.to_string(), reply.status.to_string())]);
                if let Some(id) = delivery.properties.correlation_id() {
                    properties = properties.with_correlation_id(id.clone());
                }
                let sent = channel.basic_publish(short(""), back.clone(), BasicPublishOptions::default(), &reply.data, properties).await;
                if let Err(e) = sent {
                    tracing::error!("the answer to `{name}` could not be sent: {e}");
                }
            }
            let _ = delivery.ack(BasicAckOptions::default()).await;
        });
    }
    Ok(())
}

async fn events(channel: Channel, inbox: Inbox) -> Result<()> {
    if inbox.events().is_empty() {
        return Ok(());
    }
    // No question can have a `:` in its name, and so the same queue.
    let queue = format!("{}:events", inbox.service());
    declare_events(&channel).await?;
    channel.queue_declare(short(&queue), QueueDeclareOptions::durable(), FieldTable::default()).await.map_err(error)?;
    for name in inbox.events() {
        channel
            .queue_bind(short(&queue), short(EVENTS), short(&routing_key(name)), QueueBindOptions::default(), FieldTable::default())
            .await
            .map_err(error)?;
    }
    let mut consumer = consume(&channel, &queue).await?;
    while let Some(delivery) = next(&mut consumer, &channel, &inbox).await? {
        let to = inbox.clone();
        inbox.spawn(async move {
            let done = to.event(read(delivery.routing_key.to_string(), &delivery)).await;
            let confirmed = match done {
                true => delivery.ack(BasicAckOptions::default()).await,
                false => delivery.nack(BasicNackOptions { requeue: true, ..Default::default() }).await,
            };
            if let Err(e) = confirmed {
                tracing::warn!("`{}` was handled but could not be confirmed, so it will arrive again: {e}", delivery.routing_key);
            }
        });
    }
    Ok(())
}

#[async_trait::async_trait]
impl Connects for RabbitMq {
    async fn connect(&self, _name: &str, _question: bool) -> Result<()> {
        self.channels().await.map(|_| ())
    }
}

#[async_trait::async_trait]
impl Transport for RabbitMq {
    async fn emit(&self, message: Message) -> Result<()> {
        let (channel, ..) = self.channels().await?;
        let key = short(&routing_key(&message.name));
        // Kept on disk.
        let properties = properties(message.headers).with_delivery_mode(2);
        let sent = channel.basic_publish(short(EVENTS), key, BasicPublishOptions::default(), &message.data, properties).await;
        match sent.map_err(error)?.await.map_err(error)? {
            Confirmation::Nack(_) => Err(Error::unavailable(format!("RabbitMQ did not accept `{}`", message.name))),
            _ => Ok(()),
        }
    }

    async fn ask(&self, message: Message) -> Result<Reply> {
        let (_, channel, waiting) = self.channels().await?;
        let id = uuid::Uuid::new_v4().to_string();
        let answer = waiting.add(&id);
        let expires: u128 = message.header(EXPIRES).and_then(|at| at.parse().ok()).unwrap_or(0);
        let left = expires.saturating_sub(unix_ms()).max(1);
        let properties = properties(message.headers)
            .with_reply_to(short(ANSWERS))
            .with_correlation_id(short(&id))
            .with_expiration(short(&left.to_string()));
        let options = BasicPublishOptions { mandatory: true, ..Default::default() };
        let key = short(&routing_key(&message.name));
        let sent = channel.basic_publish(short(""), key, options, &message.data, properties).await;
        match sent.map_err(error)?.await.map_err(error)? {
            Confirmation::Ack(None) | Confirmation::NotRequested => answer.wait().await,
            _ => Err(Error::unavailable(format!("no service answers `{}`", message.name))),
        }
    }

    async fn listen(&self, inbox: Inbox) -> Result<()> {
        let connection = self.connect().await?;
        let mut running = Vec::new();
        for name in inbox.questions() {
            let channel = connection.create_channel().await.map_err(error)?;
            let most = u16::try_from(inbox.at_once()).unwrap_or(u16::MAX);
            channel.basic_qos(most, BasicQosOptions::default()).await.map_err(error)?;
            running.push(futures_util::FutureExt::boxed(questions(channel, name.clone(), inbox.clone())));
        }
        let channel = connection.create_channel().await.map_err(error)?;
        channel.basic_qos(u16::try_from(inbox.at_once()).unwrap_or(u16::MAX), BasicQosOptions::default()).await.map_err(error)?;
        running.push(futures_util::FutureExt::boxed(events(channel, inbox.clone())));
        futures_util::future::try_join_all(running).await?;
        inbox.finish().await;
        let _ = connection.close(200, short("stopped")).await;
        Ok(())
    }
}
