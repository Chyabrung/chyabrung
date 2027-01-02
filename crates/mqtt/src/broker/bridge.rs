//! Bridges: messages that travel between this broker and another one.

use super::RunningBroker;
use crate::client::{Client, Options};
use crate::message::{Message, Payload};
use crate::packet::{QoS, RetainHandling};
use chyabrung_core::{Error, Result};
use futures_util::StreamExt;
use std::sync::Arc;
use std::time::Duration;

/// Connects a broker to another one, such as the broker of a building to one
/// in the cloud. Messages wait while there is no connection.
///
/// ```no_run
/// # use chyabrung_mqtt::{Bridge, Broker, Client};
/// # use std::time::Duration;
/// let cloud = Client::options("mqtts://house-7:secret@mqtt.example.com").client_id("house-7").keep_session(Duration::from_secs(86_400));
/// Broker::new().bridge(Bridge::new(cloud).send("home/#").receive("commands/#").prefix("houses/7/"));
/// ```
#[must_use = "add it to a broker: `Broker::new().bridge(...)`"]
#[derive(Debug, Clone)]
pub struct Bridge {
    options: Options,
    send: Vec<String>,
    receive: Vec<String>,
    prefix: String,
}

/// Brokers a message went through, so that it does not go in circles.
const THROUGH: &str = "chy-bridged";

impl Bridge {
    /// A bridge to the broker that these options connect to.
    pub fn new(options: Options) -> Self {
        Self { options, send: Vec::new(), receive: Vec::new(), prefix: String::new() }
    }

    /// Send the messages of these topics there.
    pub fn send(mut self, filter: impl Into<String>) -> Self {
        self.send.push(filter.into());
        self
    }

    /// Take the messages of these topics from there.
    pub fn receive(mut self, filter: impl Into<String>) -> Self {
        self.receive.push(filter.into());
        self
    }

    /// Topics start with this on the other side: `home/lamp` here is
    /// `houses/7/home/lamp` there.
    pub fn prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    pub(crate) fn check(&self) -> Result<()> {
        if self.send.is_empty() && self.receive.is_empty() {
            return Err(Error::internal("a bridge needs topics: `.send(\"home/#\")` or `.receive(\"commands/#\")`"));
        }
        match self.send.iter().chain(&self.receive).find(|f| !crate::topic::is_filter(f)) {
            Some(filter) => Err(Error::internal(format!("the bridge has a topic that is not valid: `{filter}`"))),
            None => Ok(()),
        }
    }

    /// Run until the clients end.
    pub(crate) fn start(self, broker: &RunningBroker) -> Result<()> {
        let id: Arc<str> = broker.id().into();
        let there = self.options.start()?;
        // Its own session outlives a full buffer of the other side.
        let here = broker.options().receive_maximum(1000).start()?;
        for filter in self.send {
            let prefix = self.prefix.clone();
            let topic = move |topic: &str| Some(format!("{prefix}{topic}"));
            tokio::spawn(carry(here.clone(), there.clone(), filter, topic, id.clone()));
        }
        for filter in self.receive {
            let prefix = self.prefix.clone();
            let filter = format!("{prefix}{filter}");
            let topic = move |topic: &str| topic.strip_prefix(&prefix).map(str::to_string);
            tokio::spawn(carry(there.clone(), here.clone(), filter, topic, id.clone()));
        }
        Ok(())
    }
}

async fn carry(from: Client, to: Client, filter: String, topic: impl Fn(&str) -> Option<String>, id: Arc<str>) {
    loop {
        let subscribed = from.subscribe(&filter).qos(QoS::ExactlyOnce).no_local().retain_as_published().retained(RetainHandling::Always).await;
        match subscribed {
            Ok(messages) => {
                // Many at once, sent in their order. A message is confirmed when it arrived there.
                let all = futures_util::stream::unfold(messages, |mut m| async move { m.next_with_receipt().await.map(|next| (next, m)) });
                let sent = all.map(|(message, receipt)| {
                    let passing = pass(&to, message, &topic, &id);
                    async move {
                        passing.await;
                        drop(receipt);
                    }
                });
                let sent = sent.buffered(100);
                sent.for_each(|()| std::future::ready(())).await;
                // It ended for good.
                return;
            }
            Err(e) => {
                tracing::warn!("a bridge can't receive `{filter}` yet: {}", e.message());
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    }
}

async fn pass(to: &Client, message: Message, topic: &impl Fn(&str) -> Option<String>, id: &str) {
    let through = message.property(THROUGH).unwrap_or_default();
    if through.split(',').any(|t| t == id) {
        return;
    }
    let through = if through.is_empty() { id.to_string() } else { format!("{through},{id}") };
    let Some(topic) = topic(&message.topic) else { return };
    let payload = Payload { data: message.data.clone(), content_type: message.properties.content_type.clone() };
    // It waits here for as long as the other side is away.
    let mut publish = to.publish(&topic, payload).qos(message.qos).timeout(Duration::from_secs(30 * 86_400));
    for (name, value) in message.properties.user.iter().filter(|(n, _)| n != THROUGH) {
        publish = publish.property(name, value);
    }
    publish = publish.property(THROUGH, through);
    if message.retained {
        publish = publish.retain();
    }
    if let Some(expiry) = message.properties.message_expiry {
        publish = publish.expires(Duration::from_secs(u64::from(expiry)));
    }
    if let Some(answers) = &message.properties.response_topic {
        publish = publish.response_topic(answers).correlation_data(message.properties.correlation_data.clone());
    }
    if let Err(e) = publish.await {
        tracing::error!("a bridge could not pass on a message to `{topic}`: {}", e.message());
    }
}
