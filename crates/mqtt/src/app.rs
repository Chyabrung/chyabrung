//! MQTT in an app: handlers for topics, live pages, and a way in for browsers.

use crate::broker::RunningBroker;
use crate::client::{from_env, lock, Ask, Client, Messages, Options, PublishMessage, Subscribe};
use crate::message::{IntoPayload, Message, Receipt};
use crate::packet::QoS;
use crate::topic::Topic;
use chyabrung_core::error::ErrorReport;
use chyabrung_core::extract::{current_state, FromRequestParts};
use chyabrung_core::handler::{into_endpoint, Endpoint, Handler};
use chyabrung_core::sse::{Event, Sse};
use chyabrung_core::{client as web, live, visitor_ip, App, AppService, Body, Error, PathParams, Request, Response, Result};
use chyabrung_ws::WebSocketUpgrade;
use futures_util::StreamExt;
use http::{header, HeaderValue, Method};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{watch, Semaphore};

/// MQTT for an app: where the broker is, and what to do with messages. Add it
/// with [`MqttApp::mqtt`].
///
/// ```no_run
/// # use chyabrung_core::prelude::*;
/// # use chyabrung_mqtt::{Mqtt, MqttApp, Topics};
/// fn topics(mqtt: &mut Topics) {
///     mqtt.on("home/{room}/temperature", measured);
/// }
///
/// async fn measured(Path(room): Path<String>, Json(degrees): Json<f64>) {
///     println!("{room}: {degrees} °C");
/// }
///
/// App::new().mqtt(Mqtt::new(topics));
/// ```
#[must_use = "add it to the app: `App::new().mqtt(...)`"]
pub struct Mqtt {
    source: Source,
    topics: Topics,
    at_once: usize,
    tries: u32,
    retry_after: Duration,
}

#[derive(Clone)]
enum Source {
    Env,
    Options(Box<Options>),
    Broker(RunningBroker),
}

impl std::fmt::Debug for Mqtt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mqtt").field("topics", &self.topics).finish_non_exhaustive()
    }
}

impl Mqtt {
    /// The topics this app listens to. The broker is the one in `MQTT_URL`.
    pub fn new(topics: impl FnOnce(&mut Topics)) -> Self {
        let mut list = Topics::default();
        topics(&mut list);
        Self { source: Source::Env, topics: list, at_once: 50, tries: 3, retry_after: Duration::from_secs(1) }
    }

    /// Use the broker at this address instead of `MQTT_URL`.
    pub fn url(self, url: &str) -> Self {
        self.options(Client::options(url))
    }

    /// Connect with these options instead of `MQTT_URL`.
    pub fn options(mut self, options: Options) -> Self {
        self.source = Source::Options(Box::new(options));
        self
    }

    /// Use a broker that runs in this program. It stops with the app.
    pub fn broker(mut self, broker: &RunningBroker) -> Self {
        self.source = Source::Broker(broker.clone());
        self
    }

    /// How many messages are handled at the same time (50).
    pub fn at_once(mut self, count: u16) -> Self {
        self.at_once = usize::from(count.max(1));
        self
    }

    /// How often a handler that fails is tried (3), and the first wait
    /// between (1 second). Each wait is twice as long as the one before.
    pub fn tries(mut self, tries: u32, wait: Duration) -> Self {
        (self.tries, self.retry_after) = (tries.max(1), wait);
        self
    }
}

type Only = Box<dyn Fn(&Message) -> bool + Send + Sync>;
type Change = Box<dyn Fn(Message) -> Option<Message> + Send + Sync>;

enum Work {
    Handler(Endpoint),
    Refresh(String),
    Forward { url: String, headers: Vec<(String, String)> },
}

struct Entry {
    topic: Result<Topic>,
    qos: QoS,
    group: Option<String>,
    only: Vec<Only>,
    map: Vec<Change>,
    work: Work,
}

/// What an app does with topics. From [`Mqtt::new`].
#[derive(Default)]
pub struct Topics {
    list: Vec<Entry>,
}

impl std::fmt::Debug for Topics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.list.iter().filter_map(|e| e.topic.as_ref().ok()).map(Topic::pattern)).finish()
    }
}

impl Topics {
    fn add(&mut self, topic: &str, work: Work) -> TopicOptions<'_> {
        let at = self.list.len();
        let (only, map) = (Vec::new(), Vec::new());
        self.list.push(Entry { topic: Topic::new(topic), qos: QoS::AtLeastOnce, group: None, only, map, work });
        TopicOptions { entry: &mut self.list[at] }
    }

    /// Handle the messages of a topic. `{room}` stands for one part, and the
    /// handler gets it with `Path`. It can take `Json`, `String`, `State`,
    /// [`Message`] and everything else that handlers of routes take.
    pub fn on<H: Handler<T>, T: 'static>(&mut self, topic: &str, handler: H) -> TopicOptions<'_> {
        self.add(topic, Work::Handler(into_endpoint(handler)))
    }

    /// Show the newest state on open pages: everybody with
    /// `data-live` on `live::listen(name)` fetches that part of the page
    /// again. At most twice a second, however many messages come.
    pub fn refresh(&mut self, topic: &str, name: &str) -> TopicOptions<'_> {
        self.add(topic, Work::Refresh(name.to_string()))
    }

    /// Send the messages on to a web address, as `{ "topic": .., "data": .. }`.
    pub fn forward(&mut self, topic: &str, url: &str) -> TopicOptions<'_> {
        self.add(topic, Work::Forward { url: url.to_string(), headers: Vec::new() })
    }
}

/// Options of a topic, from [`Topics::on`].
pub struct TopicOptions<'a> {
    entry: &'a mut Entry,
}

impl std::fmt::Debug for TopicOptions<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TopicOptions").finish_non_exhaustive()
    }
}

impl TopicOptions<'_> {
    /// With this QoS (1).
    pub fn qos(self, qos: impl Into<QoS>) -> Self {
        self.entry.qos = qos.into();
        self
    }

    /// Share the messages among the copies of this app: each goes to one.
    pub fn group(self, name: &str) -> Self {
        self.entry.group = Some(name.to_string());
        self
    }

    /// Only messages for which this is true.
    pub fn only(self, check: impl Fn(&Message) -> bool + Send + Sync + 'static) -> Self {
        self.entry.only.push(Box::new(check));
        self
    }

    /// Change each message first, or leave it out with `None`.
    pub fn map(self, change: impl Fn(Message) -> Option<Message> + Send + Sync + 'static) -> Self {
        self.entry.map.push(Box::new(change));
        self
    }

    /// With [`Topics::forward`]: send this header along, such as `authorization`.
    pub fn header(self, name: &str, value: impl Into<String>) -> Self {
        if let Work::Forward { headers, .. } = &mut self.entry.work {
            headers.push((name.to_string(), value.into()));
        }
        self
    }
}

/// The connection of an app, made when it is first used.
#[derive(Clone)]
struct Connected {
    source: Source,
    client: Arc<Mutex<Option<Client>>>,
}

static RUNNING: Mutex<Option<Connected>> = Mutex::new(None);

impl Connected {
    fn client(&self) -> Result<Client> {
        let mut client = lock(&self.client);
        if let Some(client) = &*client {
            if !client.has_ended() {
                return Ok(client.clone());
            }
        }
        let new = match &self.source {
            Source::Env => return from_env(),
            Source::Options(options) => options.as_ref().clone().start()?,
            Source::Broker(broker) => broker.options().start()?,
        };
        Ok(client.insert(new).clone())
    }
}

fn connected() -> Option<Connected> {
    current_state::<Connected>().or_else(|| lock(&RUNNING).clone())
}

/// The app's connection to its broker. Without [`MqttApp::mqtt`], the one in `MQTT_URL`.
pub fn client() -> Result<Client> {
    match connected() {
        Some(connected) => connected.client(),
        None => from_env(),
    }
}

/// Send a message: `mqtt::publish("home/lamp", "on").await?`. See [`Client::publish`].
pub fn publish(topic: impl Into<String>, data: impl IntoPayload) -> PublishMessage {
    PublishMessage::new(client(), topic, data)
}

/// Receive the messages of these topics. See [`Client::subscribe`].
pub fn subscribe(filter: impl Into<String>) -> Subscribe {
    Subscribe::new(client(), filter.into())
}

/// Ask for something and wait for the answer. See [`Client::ask`].
pub fn ask(topic: impl Into<String>, data: impl IntoPayload) -> Ask {
    Ask::new(client(), topic, data)
}

/// Adds MQTT to an [`App`].
pub trait MqttApp {
    /// Connect this app to an MQTT broker and handle its messages.
    fn mqtt(self, mqtt: Mqtt) -> Self;
}

impl MqttApp for App {
    fn mqtt(self, mqtt: Mqtt) -> Self {
        let Mqtt { source, topics, at_once, tries, retry_after } = mqtt;
        let connected = Connected { source, client: Arc::default() };
        let twice = self.state_map().contains::<Connected>();
        self.state(connected.clone()).on_listen(move |app, stop| {
            if twice {
                return Err(Error::internal("the app has two `.mqtt(...)`: put all topics into one"));
            }
            let mut entries = Vec::new();
            for entry in topics.list {
                let topic = entry.topic?;
                entries.push(Ready { topic, qos: entry.qos, group: entry.group, only: entry.only, map: entry.map, work: entry.work });
            }
            let client = connected.client()?;
            *lock(&RUNNING) = Some(connected.clone());
            let run = Arc::new(Running { app, places: Arc::new(Semaphore::new(at_once)), at_once, tries, retry_after });
            Ok(Box::pin(async move {
                let all = entries.into_iter().map(|entry| run.clone().listen(client.clone(), Arc::new(entry), stop.clone()));
                futures_util::future::join_all(all).await;
                let mut stop = stop;
                let _ = stop.wait_for(|stop| *stop).await;
                // Wait for the handlers that still work.
                let _ = run.places.acquire_many(at_once as u32).await;
                client.disconnect().await;
                if let Source::Broker(broker) = &connected.source {
                    broker.stop().await;
                }
            }))
        })
    }
}

struct Ready {
    topic: Topic,
    qos: QoS,
    group: Option<String>,
    only: Vec<Only>,
    map: Vec<Change>,
    work: Work,
}

/// How long an app that stops waits for the last messages.
const LAST: Duration = Duration::from_secs(5);

struct Running {
    app: AppService,
    places: Arc<Semaphore>,
    at_once: usize,
    tries: u32,
    retry_after: Duration,
}

impl Running {
    async fn listen(self: Arc<Self>, client: Client, entry: Arc<Ready>, mut stop: watch::Receiver<bool>) {
        let work = async {
            let mut wait = Duration::from_secs(1);
            loop {
                let mut subscribe = client.subscribe(entry.topic.filter()).qos(entry.qos);
                if let Some(group) = &entry.group {
                    subscribe = subscribe.group(group);
                }
                match subscribe.await {
                    Ok(messages) => {
                        tracing::info!("▐╳╳▌ listening to the MQTT topic `{}`", entry.topic.pattern());
                        return messages;
                    }
                    Err(e) => tracing::error!("can't listen to the MQTT topic `{}`: {}. Trying again", entry.topic.pattern(), e.message()),
                }
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(Duration::from_secs(30));
            }
        };
        let messages = tokio::select! {
            messages = work => messages,
            _ = stop.wait_for(|stop| *stop) => return,
        };
        self.all(&entry, messages, stop).await;
    }

    async fn all(self: Arc<Self>, entry: &Arc<Ready>, mut messages: Messages, mut stop: watch::Receiver<bool>) {
        if let Work::Refresh(name) = &entry.work {
            tokio::select! {
                () = self.refresh(entry, name, messages) => {}
                _ = stop.wait_for(|stop| *stop) => {}
            }
            return;
        }
        let mut until = None;
        loop {
            // First a place, then a message: what can't be worked on yet waits at the broker.
            let Ok(place) = self.places.clone().acquire_owned().await else { return };
            let next = async {
                match until {
                    Some(until) => tokio::time::timeout_at(until, messages.next_with_receipt()).await.ok().flatten(),
                    None => messages.next_with_receipt().await,
                }
            };
            let next = tokio::select! {
                next = next => next,
                _ = stop.wait_for(|stop| *stop), if until.is_none() => {
                    // Handle what is on its way, and take no more.
                    messages.unsubscribe();
                    until = Some(tokio::time::Instant::now() + LAST);
                    continue;
                }
            };
            let Some((message, receipt)) = next else { return };
            let Some(message) = entry.wants(message) else { continue };
            let (run, entry) = (self.clone(), entry.clone());
            tokio::spawn(async move {
                run.handle(&entry, message, receipt).await;
                drop(place);
            });
        }
    }

    /// Many messages become one visit to the page.
    async fn refresh(&self, entry: &Ready, name: &str, mut messages: Messages) {
        const PAUSE: Duration = Duration::from_millis(500);
        let mut last: Option<tokio::time::Instant> = None;
        while let Some(message) = messages.next().await {
            if entry.wants(message).is_none() {
                continue;
            }
            if let Some(last) = last {
                let until = last + PAUSE;
                while let Ok(Some(_)) = tokio::time::timeout_at(until, messages.next()).await {}
            }
            self.app.scope(async { live::refresh(name) }).await;
            last = Some(tokio::time::Instant::now());
        }
    }

    async fn handle(&self, entry: &Ready, message: Message, receipt: Receipt) {
        let mut wait = self.retry_after;
        for attempt in 1..=self.tries {
            let (status, error) = match &entry.work {
                Work::Handler(endpoint) => {
                    let res = self.app.handle(endpoint, request(entry, &message)).await;
                    let error = res.extensions().get::<ErrorReport>().map(|r| r.message.clone());
                    (res.status().as_u16(), error.unwrap_or_else(|| format!("it answered {}", res.status())))
                }
                Work::Forward { url, headers } => {
                    let post = web::post(url).json(message.to_value()).headers(headers.clone());
                    match post.timeout(Duration::from_secs(10)).send().await {
                        Ok(res) => (res.status().as_u16(), format!("{url} answered {}", res.status())),
                        Err(e) => (503, e.to_string()),
                    }
                }
                Work::Refresh(_) => return,
            };
            if status < 400 {
                break;
            }
            // Data that was refused is refused again.
            if (status < 500 && status != 429) || attempt == self.tries {
                tracing::error!(topic = message.topic, "gave up an MQTT message after {attempt} tries: {error}");
                break;
            }
            tracing::warn!(topic = message.topic, "an MQTT message failed (try {attempt} of {}): {error}", self.tries);
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(Duration::from_secs(60));
        }
        drop(receipt);
    }
}

impl std::fmt::Debug for Running {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Running").field("at_once", &self.at_once).finish_non_exhaustive()
    }
}

impl Ready {
    fn wants(&self, message: Message) -> Option<Message> {
        if !self.only.iter().all(|check| check(&message)) {
            return None;
        }
        self.map.iter().try_fold(message, |message, change| change(message))
    }
}

/// The message as the request its handler gets.
fn request(entry: &Ready, message: &Message) -> Request {
    let mut req = Request::new(Body::from(message.data.clone()));
    *req.method_mut() = Method::POST;
    let path = percent_encoding::utf8_percent_encode(&message.topic, percent_encoding::NON_ALPHANUMERIC).to_string();
    if let Ok(uri) = format!("/{}", path.replace("%2F", "/")).parse() {
        *req.uri_mut() = uri;
    }
    req.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    req.extensions_mut().insert(PathParams(entry.topic.values(&message.topic)));
    req.extensions_mut().insert(message.clone());
    req
}

// ---- pages that stay up to date ----------------------------------------

/// The messages of these topics for a page, as server-sent events. Each holds
/// `{ "topic": .., "data": .. }`:
///
/// ```no_run
/// # use chyabrung_core::prelude::*;
/// # use chyabrung_core::sse::Sse;
/// # use chyabrung_mqtt as mqtt;
/// async fn temperatures() -> Result<Sse> {
///     mqtt::sse("home/+/temperature").await
/// }
/// ```
///
/// Whoever may open the route sees the messages: put your login in front.
pub async fn sse(filter: &str) -> Result<Sse> {
    sse_with(filter, |message| Some(Event::default().data(message.to_value().to_string()))).await
}

/// Like [`sse`], with an event of your own for each message. `None` leaves it out.
pub async fn sse_with(filter: &str, event: impl Fn(Message) -> Option<Event> + Send + Sync + 'static) -> Result<Sse> {
    let messages = subscribe(filter).await?;
    let events = messages.filter_map(move |message| std::future::ready(event(message)));
    let hello = futures_util::stream::iter([Event::default().comment("connected")]);
    Ok(Sse::new(hello.chain(events)).keep_alive(Duration::from_secs(20)))
}

/// The messages of these topics for a page, over a WebSocket. Each is the
/// text `{ "topic": .., "data": .. }`. What the page sends is not read.
///
/// ```no_run
/// # use chyabrung_core::prelude::*;
/// # use chyabrung_mqtt as mqtt;
/// # use chyabrung_ws::WebSocketUpgrade;
/// async fn temperatures(ws: WebSocketUpgrade) -> Result<Response> {
///     mqtt::socket(ws, "home/+/temperature").await
/// }
/// ```
pub async fn socket(ws: WebSocketUpgrade, filter: &str) -> Result<Response> {
    let mut messages = subscribe(filter).await?;
    Ok(ws.on_upgrade(|mut socket| async move {
        let mut alive = tokio::time::interval(Duration::from_secs(20));
        loop {
            let next = tokio::select! {
                message = messages.next() => match message {
                    Some(message) => chyabrung_ws::Message::Text(message.to_value().to_string()),
                    None => break,
                },
                _ = alive.tick() => chyabrung_ws::Message::Ping(Vec::new()),
                got = socket.recv() => match got {
                    Some(Ok(chyabrung_ws::Message::Close(_)) | Err(_)) | None => break,
                    Some(Ok(_)) => continue,
                },
            };
            let sent = tokio::time::timeout(Duration::from_secs(30), socket.send(next)).await;
            if !matches!(sent, Ok(Ok(()))) {
                break;
            }
        }
    }))
}

/// Lets browsers speak MQTT with the broker of this app, on its own port:
/// `route.get("/mqtt", mqtt::websocket)`. They log in like all other clients,
/// and the broker's rules for addresses count here too. Behind a proxy, set
/// `TRUST_PROXY`, or all visitors look like one.
pub async fn websocket(req: Request) -> Result<Response> {
    let Some(Connected { source: Source::Broker(broker), .. }) = connected() else {
        return Err(Error::internal("`mqtt::websocket` needs a broker in this app: `.mqtt(Mqtt::new(topics).broker(&broker))`"));
    };
    let ip = visitor_ip(&req).ok_or_else(|| Error::internal("the address of the visitor is not known"))?;
    if !broker.lets_in(ip) {
        return Err(Error::too_many_requests("No connection to the MQTT broker from here now: try again later"));
    }
    let (mut parts, _) = req.into_parts();
    let ws = WebSocketUpgrade::from_request_parts(&mut parts).await?;
    Ok(ws.max_message_size(1024 * 1024).on_upgrade(move |socket| broker.serve_socket(socket, ip)))
}
