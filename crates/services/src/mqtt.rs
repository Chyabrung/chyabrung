//! Messages over MQTT 5.

use crate::inbox::Inbox;
use crate::message::{matches, Message, Reply};
use crate::transport::{Transport, Waiting};
use crate::url::{failed, Url};
use chyabrung_core::{Error, Result};
use rumqttc::{
    AsyncClient, Event, EventLoop, MqttOptions, Packet, PubAckReason, Publish, PublishNoticeError, PublishOptions, PublishProperties,
    PublishResult, QoS, SubscribeFilter, SubscribeReasonCode, Transport as Wire,
};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::watch;

const STATUS: &str = "status";
/// The largest message, in bytes.
const LARGEST: u32 = 8 * 1024 * 1024;

/// `orders.*` and `sensors/**` as MQTT writes them.
fn topic(name: &str) -> String {
    name.replace('.', "/").replace("**", "#").replace('*', "+")
}

fn read(publish: &Publish) -> Message {
    let mut message = Message::received(String::from_utf8_lossy(&publish.topic), publish.payload.clone());
    for (key, value) in publish.properties.iter().flat_map(|p| &p.user_properties) {
        message.headers.insert(key.to_ascii_lowercase(), value.clone());
    }
    message
}

pub(crate) struct Mqtt {
    host: String,
    port: u16,
    login: Option<(String, String)>,
    encrypted: bool,
    sender: OnceLock<Sender>,
}

/// The connection for sending.
struct Sender {
    client: AsyncClient,
    ready: watch::Receiver<bool>,
    /// The topic on which this app gets its answers.
    answers: String,
    waiting: Waiting,
    receiving: tokio::task::JoinHandle<()>,
}

impl Sender {
    /// Send a message and wait until the server has it. `false` when nobody listens.
    async fn publish(&self, message: &Message, properties: PublishProperties) -> Result<bool> {
        let options = PublishOptions::at_least_once().properties(properties);
        let sent = self.client.publish_tracked(topic(&message.name), message.data.clone(), options).await;
        let refused = |reason| Error::unavailable(format!("the MQTT server refused `{}`: {reason:?}", message.name));
        match sent.map_err(|e| failed("MQTT", e))?.wait_async().await {
            Ok(PublishResult::Qos1(ack)) => match ack.reason {
                PubAckReason::Success => Ok(true),
                PubAckReason::NoMatchingSubscribers => Ok(false),
                reason => Err(refused(reason)),
            },
            Ok(_) => Ok(true),
            Err(PublishNoticeError::V5PubAck(reason)) => Err(refused(reason)),
            Err(e) => Err(failed(&format!("the MQTT server did not confirm `{}`", message.name), e)),
        }
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        self.receiving.abort();
    }
}

/// Wait before connecting again.
async fn pause(wait: &mut Duration) {
    tokio::time::sleep(*wait).await;
    *wait = (*wait * 2).min(Duration::from_secs(30));
}

impl Mqtt {
    pub(crate) fn new(url: &Url) -> Result<Self> {
        let encrypted = url.scheme == "mqtts";
        let Some((host, port)) = url.host(if encrypted { 8883 } else { 1883 }) else {
            return Err(Error::internal("the MQTT address needs one host, such as mqtt://127.0.0.1:1883"));
        };
        let login = url.user.clone().map(|user| (user, url.password.clone().unwrap_or_default()));
        Ok(Self { host, port, login, encrypted, sender: OnceLock::new() })
    }

    fn connect(&self) -> Result<(AsyncClient, EventLoop)> {
        let id = format!("chyabrung-{}", uuid::Uuid::new_v4().simple());
        let mut options = MqttOptions::new(id, (self.host.as_str(), self.port));
        options.set_keep_alive(30).set_max_packet_size(Some(LARGEST));
        if let Some((user, password)) = &self.login {
            options.set_credentials(user.clone(), password.clone());
        }
        if self.encrypted {
            crate::url::tls();
            options.set_transport(Wire::try_tls_with_default_config().map_err(|e| failed("MQTT can't be encrypted", e))?);
        }
        AsyncClient::builder(options).capacity(1000).try_build().map_err(|e| failed("MQTT", e))
    }

    fn sender(&self) -> Result<&Sender> {
        if let Some(sender) = self.sender.get() {
            return Ok(sender);
        }
        let (client, mut connection) = self.connect()?;
        Ok(self.sender.get_or_init(|| {
            let answers = format!("chy/answers/{}", uuid::Uuid::new_v4());
            let waiting = Waiting::default();
            let (is_ready, ready) = watch::channel(false);
            let (to, topic, open) = (client.clone(), answers.clone(), waiting.clone());
            let receiving = tokio::spawn(async move {
                let mut wait = Duration::from_millis(500);
                loop {
                    match connection.poll().await {
                        Ok(Event::Incoming(Packet::ConnAck(_))) => {
                            wait = Duration::from_millis(500);
                            let _ = to.try_subscribe(topic.clone(), QoS::AtLeastOnce);
                        }
                        Ok(Event::Incoming(Packet::SubAck(_))) => {
                            is_ready.send_replace(true);
                        }
                        Ok(Event::Incoming(Packet::Publish(publish))) => {
                            let Some(properties) = &publish.properties else { continue };
                            let Some(id) = &properties.correlation_data else { continue };
                            let status = properties.user_properties.iter().find(|(k, _)| k == STATUS).and_then(|(_, v)| v.parse().ok());
                            let reply = Reply { status: status.unwrap_or(200), data: publish.payload.clone() };
                            open.resolve(&String::from_utf8_lossy(id), reply);
                        }
                        Ok(_) => {}
                        Err(e) => {
                            is_ready.send_replace(false);
                            open.clear();
                            tracing::warn!("no connection to MQTT: {e}");
                            pause(&mut wait).await;
                        }
                    }
                }
            });
            Sender { client, ready, answers, waiting, receiving }
        }))
    }

    async fn ready(&self) -> Result<&Sender> {
        let sender = self.sender()?;
        let mut ready = sender.ready.clone();
        let connected = tokio::time::timeout(Duration::from_secs(5), ready.wait_for(|r| *r)).await.is_ok_and(|r| r.is_ok());
        match connected {
            true => Ok(sender),
            false => Err(Error::unavailable("can't connect to MQTT: is the server running?")),
        }
    }
}

fn properties(message: &Message) -> PublishProperties {
    PublishProperties {
        content_type: Some("application/json".into()),
        user_properties: message.headers.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        ..Default::default()
    }
}

/// Handle one message that arrived.
fn handle(inbox: &Inbox, client: &AsyncClient, publish: Publish) {
    let message = read(&publish);
    let (to, client) = (inbox.clone(), client.clone());
    if !inbox.questions().iter().any(|name| matches(name, &message.name)) {
        inbox.spawn(async move {
            to.event(message).await;
        });
        return;
    }
    let asked = publish.properties.unwrap_or_default();
    inbox.spawn(async move {
        let reply = to.answer(message).await;
        let Some(back) = asked.response_topic else { return };
        let properties = PublishProperties {
            correlation_data: asked.correlation_data,
            content_type: Some("application/json".into()),
            user_properties: vec![(STATUS.into(), reply.status.to_string())],
            ..Default::default()
        };
        if let Err(e) = client.publish(back, reply.data, PublishOptions::at_least_once().properties(properties)).await {
            tracing::error!("an answer could not be sent: {e}");
        }
    });
}

#[async_trait::async_trait]
impl Transport for Mqtt {
    async fn emit(&self, message: Message) -> Result<()> {
        let sender = self.ready().await?;
        sender.publish(&message, properties(&message)).await.map(|_| ())
    }

    async fn ask(&self, message: Message) -> Result<Reply> {
        let sender = self.ready().await?;
        let id = uuid::Uuid::new_v4().to_string();
        let answer = sender.waiting.add(&id);
        let mut properties = properties(&message);
        properties.response_topic = Some(sender.answers.clone());
        properties.correlation_data = Some(id.into());
        match sender.publish(&message, properties).await? {
            true => answer.wait().await,
            false => Err(Error::unavailable(format!("no service answers `{}`", message.name))),
        }
    }

    async fn listen(&self, inbox: Inbox) -> Result<()> {
        let (client, mut connection) = self.connect()?;
        let filters: Arc<Vec<SubscribeFilter>> = Arc::new(
            inbox
                .questions()
                .iter()
                .chain(inbox.events())
                .map(|name| SubscribeFilter::new(format!("$share/{}/{}", inbox.service(), topic(name)), QoS::AtLeastOnce))
                .collect(),
        );
        // Keeps the connection alive while the last answers are sent.
        let finished = async {
            inbox.stopped().await;
            for filter in filters.iter() {
                let _ = client.unsubscribe(filter.path.clone()).await;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
            inbox.finish().await;
            let _ = client.disconnect().await;
        };
        tokio::pin!(finished);
        let mut leaving = false;
        loop {
            let event = tokio::select! {
                event = connection.poll() => event,
                () = &mut finished, if !leaving => {
                    leaving = true;
                    continue;
                }
            };
            match event {
                Ok(Event::Incoming(Packet::ConnAck(_))) if !leaving => {
                    client.try_subscribe_many(filters.iter().cloned()).map_err(|e| failed("MQTT", e))?;
                }
                Ok(Event::Incoming(Packet::SubAck(ack))) => {
                    if let Some(code) = ack.return_codes.iter().find(|c| !matches!(c, SubscribeReasonCode::Success(_))) {
                        return Err(Error::unavailable(format!("the MQTT server refused to listen ({code:?}): it needs MQTT 5 with shared subscriptions")));
                    }
                }
                Ok(Event::Incoming(Packet::Publish(publish))) => handle(&inbox, &client, publish),
                Ok(_) => {}
                Err(_) if leaving => return Ok(()),
                Err(e) => return Err(failed("no connection to MQTT", e)),
            }
        }
    }
}
