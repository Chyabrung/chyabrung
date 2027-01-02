//! The client: publishing, subscribing and staying connected.

mod connection;
mod oauth;

pub use oauth::ClientCredentials;

use crate::login::ClientMethod;
use crate::message::{Delivery, IntoPayload, Message, Payload, Receipt};
use crate::net::{Tls, Wire};
use crate::packet::{fits, Filter, Properties, Publish, QoS, Reason, RetainHandling, Version, Will as WirePacketWill};
use crate::topic::{is_topic, Topic};
use crate::url::{Address, Url};
use chyabrung_core::{Error, Result};
use futures_util::future::BoxFuture;
use futures_util::Stream;
use http::StatusCode;
use std::collections::HashMap;
use std::future::{Future, IntoFuture};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch, OwnedSemaphorePermit, Semaphore};

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Who a client is. Asked for before each connection, so a token can be a new one.
pub(crate) type Credentials = Arc<dyn Fn() -> BoxFuture<'static, Result<(String, String)>> + Send + Sync>;

/// Makes the connection to a broker in the same program.
pub(crate) type Inside = Arc<dyn Fn() -> Wire + Send + Sync>;

#[derive(Clone)]
pub(crate) enum Place {
    Servers(Vec<Address>),
    Inside(Inside),
}

/// A message that the server sends when a client is gone without a goodbye.
#[derive(Debug, Clone)]
pub struct LastWill(pub(crate) Result<WirePacketWill, String>);

impl LastWill {
    /// Send this to `topic`, such as `devices/lamp/online` with `false`.
    pub fn new(topic: impl Into<String>, data: impl IntoPayload) -> Self {
        let topic = topic.into();
        let will = data.into_payload().map_err(|e| e.message().to_string()).and_then(|Payload { data, content_type }| {
            if !is_topic(&topic) || data.len() > 65_535 {
                return Err(format!("`{topic}` can't have a last will: use a topic without wildcards and at most 64 KB"));
            }
            let properties = Properties { content_type, ..Default::default() };
            Ok(WirePacketWill { topic, payload: data, qos: QoS::AtLeastOnce, retain: false, properties })
        });
        Self(will)
    }

    fn with(mut self, change: impl FnOnce(&mut WirePacketWill)) -> Self {
        if let Ok(will) = &mut self.0 {
            change(will);
        }
        self
    }

    /// With this QoS (1).
    pub fn qos(self, qos: impl Into<QoS>) -> Self {
        self.with(|w| w.qos = qos.into())
    }

    /// Let the server keep it as the latest message of its topic.
    pub fn retain(self) -> Self {
        self.with(|w| w.retain = true)
    }

    /// Wait this long first: a client that is back in time was never gone. MQTT 5.
    pub fn delay(self, delay: Duration) -> Self {
        self.with(|w| w.properties.will_delay = Some(seconds(delay)))
    }
}

pub(crate) fn seconds(time: Duration) -> u32 {
    let whole = time.as_secs() + u64::from(time.subsec_nanos() > 0);
    u32::try_from(whole).unwrap_or(u32::MAX)
}

/// How to connect. From [`Client::options`]; end with [`Options::connect`] or
/// [`Options::start`].
#[must_use = "end with `.connect().await?` or `.start()?`"]
#[derive(Clone)]
pub struct Options {
    pub(crate) place: Result<Place, String>,
    pub(crate) credentials: Option<Credentials>,
    pub(crate) method: Option<Arc<dyn ClientMethod>>,
    pub(crate) version: Version,
    pub(crate) client_id: String,
    pub(crate) clean: bool,
    pub(crate) session: Duration,
    pub(crate) keep_alive: Duration,
    pub(crate) will: Option<LastWill>,
    pub(crate) tls: Tls,
    pub(crate) receive_maximum: u16,
    pub(crate) largest: u32,
    pub(crate) aliases: u16,
    pub(crate) buffer: usize,
    pub(crate) backoff: (Duration, Duration),
    pub(crate) timeout: Duration,
    pub(crate) properties: Vec<(String, String)>,
}

impl std::fmt::Debug for Options {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Options").field("client_id", &self.client_id).field("version", &self.version).finish_non_exhaustive()
    }
}

impl Options {
    fn to(place: Result<Place, String>, login: Option<(String, String)>) -> Self {
        let options = Self {
            place,
            credentials: None,
            method: None,
            version: Version::V5,
            client_id: format!("chyabrung-{}", uuid::Uuid::new_v4().simple()),
            clean: true,
            session: Duration::ZERO,
            keep_alive: Duration::from_secs(30),
            will: None,
            tls: Tls::new(),
            receive_maximum: 100,
            largest: 8 * 1024 * 1024,
            aliases: 32,
            buffer: 1000,
            backoff: (Duration::from_millis(500), Duration::from_secs(30)),
            timeout: Duration::from_secs(10),
            properties: Vec::new(),
        };
        match login {
            Some((user, password)) => options.login(user, password),
            None => options,
        }
    }

    pub(crate) fn inside(make: Inside) -> Self {
        Self::to(Ok(Place::Inside(make)), None)
    }

    /// Log in with a name and a password (or a token as the password).
    pub fn login(self, user: impl Into<String>, password: impl Into<String>) -> Self {
        let login = (user.into(), password.into());
        self.login_with(move || {
            let login = login.clone();
            async move { Ok(login) }
        })
    }

    /// Log in with a name and a password made for each connection, such as a
    /// token that expires: `.login_with(|| async { Ok(("ann".into(), token().await?)) })`.
    pub fn login_with<F, Fut>(mut self, login: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(String, String)>> + Send + 'static,
    {
        self.credentials = Some(Arc::new(move || Box::pin(login())));
        self
    }

    /// Log in over several steps, such as with [`Scram`](crate::Scram). MQTT 5.
    pub fn method(mut self, method: impl ClientMethod) -> Self {
        self.method = Some(Arc::new(method));
        self
    }

    /// Speak MQTT 3.1.1, for servers that don't know version 5.
    pub fn version_3(mut self) -> Self {
        self.version = Version::V3;
        self
    }

    /// The name of this client at the server, by which it finds its session.
    /// Two clients with the same name push each other out.
    pub fn client_id(mut self, id: impl Into<String>) -> Self {
        self.client_id = id.into();
        self
    }

    /// Let the server keep the subscriptions and the messages that arrive while
    /// this client is away, for so long. Needs a [`Options::client_id`] that stays the same.
    pub fn keep_session(mut self, time: Duration) -> Self {
        self.session = time;
        self.clean = false;
        self
    }

    /// Forget what the server kept for this client, once, when it starts.
    pub fn clean_start(mut self) -> Self {
        self.clean = true;
        self
    }

    /// Show the server every so often that the client is there (30 seconds).
    pub fn keep_alive(mut self, every: Duration) -> Self {
        self.keep_alive = every;
        self
    }

    /// What the server sends when this client is gone without a goodbye.
    pub fn last_will(mut self, will: LastWill) -> Self {
        self.will = Some(will);
        self
    }

    /// Certificates: a private authority, or one that this client shows.
    pub fn tls(mut self, tls: Tls) -> Self {
        self.tls = tls;
        self
    }

    /// How many messages may be worked on at the same time (100). The server
    /// waits with the next ones.
    pub fn receive_maximum(mut self, count: u16) -> Self {
        self.receive_maximum = count.max(1);
        self
    }

    /// The largest packet to accept, in bytes (8 MiB).
    pub fn max_packet_size(mut self, bytes: u32) -> Self {
        self.largest = bytes.max(1024);
        self
    }

    /// How many long topics both sides may shorten to a number (32). MQTT 5.
    pub fn topic_aliases(mut self, count: u16) -> Self {
        self.aliases = count;
        self
    }

    /// How many messages wait here while there is no connection (1000).
    pub fn offline_buffer(mut self, count: usize) -> Self {
        self.buffer = count.clamp(1, Semaphore::MAX_PERMITS);
        self
    }

    /// The first and the longest wait before connecting again (500 ms, 30 s).
    /// Each try waits twice as long as the one before.
    pub fn backoff(mut self, first: Duration, longest: Duration) -> Self {
        self.backoff = (first.max(Duration::from_millis(10)), longest.max(first));
        self
    }

    /// How long connecting, and waiting for a confirmation, may take (10 seconds).
    pub fn timeout(mut self, time: Duration) -> Self {
        self.timeout = time;
        self
    }

    /// An extra value the server gets with each connection. MQTT 5.
    pub fn property(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.properties.push((name.into(), value.into()));
        self
    }

    /// Connect, and wait until it is done. Later it reconnects by itself.
    pub async fn connect(self) -> Result<Client> {
        let timeout = self.timeout;
        let client = self.launch(true)?;
        let mut state = client.inner.state.clone();
        let wait = state.wait_for(|s| !matches!(s, State::Waiting(None)));
        let now = match tokio::time::timeout(timeout + Duration::from_secs(1), wait).await {
            Ok(Ok(state)) => state.clone(),
            _ => State::Waiting(Some(Error::unavailable("the MQTT server does not answer").message().into())),
        };
        match now {
            State::Ready(_) => Ok(client),
            State::Refused(status, why) => Err(Error::new(status, why)),
            State::Waiting(why) => Err(Error::unavailable(why.unwrap_or_default())),
        }
    }

    /// Connect in the background, and keep trying. Messages wait meanwhile.
    pub fn start(self) -> Result<Client> {
        self.launch(false)
    }

    /// Whether the address and the last will can be used, without connecting.
    pub fn check(&self) -> Result<()> {
        if let Err(why) = &self.place {
            return Err(Error::internal(why.clone()));
        }
        if let Some(LastWill(Err(why))) = &self.will {
            return Err(Error::internal(why.clone()));
        }
        Ok(())
    }

    fn launch(self, first_must_work: bool) -> Result<Client> {
        self.check()?;
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return Err(Error::internal("connect to MQTT inside `#[tokio::main]`"));
        };
        let (commands, receive) = mpsc::unbounded_channel();
        let (tell, state) = watch::channel(State::Waiting(None));
        let (stop, stopped) = watch::channel(false);
        let inner = Inner {
            places: Arc::new(Semaphore::new(self.buffer)),
            buffer: self.buffer,
            timeout: self.timeout,
            version: self.version,
            commands,
            state,
            stop,
            answers: tokio::sync::Mutex::default(),
        };
        runtime.spawn(connection::drive(self, receive, tell, stopped, first_must_work));
        Ok(Client { inner: Arc::new(inner) })
    }
}

/// What the server can do. It said so when the client connected.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
#[allow(missing_docs)]
pub struct Server {
    pub version: Version,
    /// Whether it still knew the subscriptions of this client.
    pub session_present: bool,
    pub client_id: String,
    pub maximum_qos: QoS,
    pub retain: bool,
    pub wildcards: bool,
    pub shared_subscriptions: bool,
    pub subscription_ids: bool,
    /// How many messages it takes before it confirms them.
    pub receive_maximum: u16,
    pub max_packet_size: u32,
    pub topic_aliases: u16,
    pub response_information: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) enum State {
    /// No connection, and why.
    Waiting(Option<String>),
    /// It ended, and will not try again.
    Refused(StatusCode, String),
    Ready(Arc<Server>),
}

pub(crate) struct Outgoing {
    pub publish: Publish,
    pub done: Option<oneshot::Sender<Result<Sent>>>,
    pub since: tokio::time::Instant,
    /// Its place in the buffer.
    pub _place: OwnedSemaphorePermit,
}

pub(crate) struct Listener {
    pub to: mpsc::UnboundedSender<Delivery>,
    /// Messages with QoS 0 that nobody took yet.
    pub waiting: Arc<AtomicUsize>,
    /// It was there when the server confirmed a subscription.
    pub settled: bool,
    /// Whether retained messages are for it: they come for the newest listeners.
    pub fresh: bool,
}

pub(crate) enum Command {
    Publish(Box<Outgoing>),
    Subscribe { filter: Filter, listener: Listener, done: oneshot::Sender<Result<QoS>> },
    Gone(String),
    /// Unsubscribe, but give this listener what comes until the server confirms it.
    Leave(String, Arc<AtomicUsize>),
    LoginAgain(oneshot::Sender<Result<()>>),
}

/// The answers this client waits for.
struct Answers {
    topic: String,
    open: Arc<Mutex<HashMap<Vec<u8>, oneshot::Sender<Message>>>>,
    reading: tokio::task::JoinHandle<()>,
}

impl Drop for Answers {
    fn drop(&mut self) {
        self.reading.abort();
    }
}

struct Inner {
    commands: mpsc::UnboundedSender<Command>,
    state: watch::Receiver<State>,
    stop: watch::Sender<bool>,
    places: Arc<Semaphore>,
    buffer: usize,
    timeout: Duration,
    version: Version,
    answers: tokio::sync::Mutex<Option<Answers>>,
}

/// A connection to an MQTT server. Cheap to clone. It reconnects by itself and
/// ends when the last clone and the last [`Messages`] are gone.
///
/// ```no_run
/// # use chyabrung_mqtt::Client;
/// # async fn run() -> chyabrung_core::Result<()> {
/// let client = Client::connect("mqtt://127.0.0.1:1883").await?;
/// let mut messages = client.subscribe("home/+/temperature").await?;
/// client.publish("home/kitchen/temperature", 21.5).await?;
/// while let Some(message) = messages.next().await {
///     println!("{}: {}", message.topic, message.text()?);
/// }
/// # Ok(()) }
/// ```
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client").field("connected", &self.is_connected()).finish()
    }
}

fn gone() -> Error {
    Error::unavailable("the MQTT connection was ended")
}

impl Client {
    /// Connect to `mqtt://`, `mqtts://`, `ws://` or `wss://`.
    pub async fn connect(url: &str) -> Result<Self> {
        Self::options(url).connect().await
    }

    /// Connect with more than an address: a session, a last will, certificates.
    /// Several hosts with commas are tried one after another.
    pub fn options(url: &str) -> Options {
        match Url::parse(url) {
            Ok(url) => Options::to(Ok(Place::Servers(url.addresses)), url.login),
            Err(e) => Options::to(Err(e.message().to_string()), None),
        }
    }

    /// Send a message: text, a number, or `data! { on: true }`. Waiting for it
    /// waits until the server has it.
    pub fn publish(&self, topic: impl Into<String>, data: impl IntoPayload) -> PublishMessage {
        PublishMessage { client: Ok(self.clone()), out: Out::new(topic, data) }
    }

    /// Receive the messages of these topics: `home/+/temperature`, `home/#`.
    /// `$share/workers/home/#` shares them with the others in the group `workers`.
    pub fn subscribe(&self, filter: impl Into<String>) -> Subscribe {
        Subscribe::new(Ok(self.clone()), filter.into())
    }

    /// Ask for something and wait for the answer. Needs MQTT 5.
    ///
    /// ```no_run
    /// # async fn run(client: chyabrung_mqtt::Client) -> chyabrung_core::Result<()> {
    /// let answer = client.ask("lamps/kitchen/status", "").await?;
    /// # Ok(()) }
    /// ```
    pub fn ask(&self, topic: impl Into<String>, data: impl IntoPayload) -> Ask {
        Ask { client: Ok(self.clone()), out: Out::new(topic, data) }
    }

    /// Answer a message that was sent with [`Client::ask`].
    pub fn answer(&self, question: &Message, data: impl IntoPayload) -> PublishMessage {
        let topic = question.properties.response_topic.clone();
        let mut answer = self.publish(topic.clone().unwrap_or_default(), data);
        if topic.is_none() {
            answer.out.publish = Err(Error::bad_request(format!("the message on `{}` does not ask for an answer", question.topic)));
        }
        if let Ok(publish) = &mut answer.out.publish {
            publish.properties.correlation_data = question.properties.correlation_data.clone();
        }
        answer
    }

    /// Whether there is a connection now.
    pub fn is_connected(&self) -> bool {
        matches!(*self.inner.state.borrow(), State::Ready(_))
    }

    /// Whether it ended for good, by [`Client::disconnect`] or a refused first login.
    pub fn has_ended(&self) -> bool {
        self.inner.commands.is_closed()
    }

    /// Wait until there is a connection, or fail after the timeout.
    pub async fn ready(&self) -> Result<Arc<Server>> {
        let mut state = self.inner.state.clone();
        let wait = state.wait_for(|s| !matches!(s, State::Waiting(_)));
        let now = match tokio::time::timeout(self.inner.timeout, wait).await {
            Ok(Ok(state)) => state.clone(),
            Ok(Err(_)) => return Err(gone()),
            Err(_) => self.inner.state.borrow().clone(),
        };
        match now {
            State::Ready(server) => Ok(server),
            State::Refused(status, why) => Err(Error::new(status, why)),
            State::Waiting(why) => {
                let why = why.map(|w| format!(": {w}")).unwrap_or_default();
                Err(Error::unavailable(format!("no connection to the MQTT server{why}")))
            }
        }
    }

    /// Wait until the connection is lost or made: `true` when there is one.
    /// `None` when it ended for good.
    pub async fn changed(&self) -> Option<bool> {
        let mut state = self.inner.state.clone();
        let before = matches!(*state.borrow_and_update(), State::Ready(_));
        let now = state.wait_for(|s| matches!(s, State::Ready(_)) != before).await.ok()?;
        Some(matches!(*now, State::Ready(_)))
    }

    /// Log in again on the open connection, for tokens that expire. Needs
    /// [`Options::method`].
    pub async fn login_again(&self) -> Result<()> {
        let (done, wait) = oneshot::channel();
        self.command(Command::LoginAgain(done))?;
        self.within(wait, || Error::unavailable("the MQTT server did not answer the login")).await
    }

    /// Send what still waits, say goodbye and end the connection.
    pub async fn disconnect(&self) {
        self.inner.stop.send_replace(true);
        self.inner.commands.closed().await;
    }

    fn command(&self, command: Command) -> Result<()> {
        self.inner.commands.send(command).map_err(|_| self.why_ended())
    }

    fn why_ended(&self) -> Error {
        match &*self.inner.state.borrow() {
            State::Refused(status, why) => Error::new(*status, why.clone()),
            _ => gone(),
        }
    }

    async fn within<T>(&self, wait: oneshot::Receiver<Result<T>>, late: impl FnOnce() -> Error) -> Result<T> {
        match tokio::time::timeout(self.inner.timeout, wait).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(self.why_ended()),
            Err(_) => Err(late()),
        }
    }

    /// The topic for answers, listening since the first question.
    async fn answers(&self) -> Result<(String, Arc<Mutex<HashMap<Vec<u8>, oneshot::Sender<Message>>>>)> {
        if self.inner.version == Version::V3 {
            return Err(Error::internal("`ask` needs MQTT 5: remove `.version_3()`"));
        }
        let mut answers = self.inner.answers.lock().await;
        if let Some(answers) = &*answers {
            return Ok((answers.topic.clone(), answers.open.clone()));
        }
        let server = self.ready().await?;
        let prefix = server.response_information.clone().unwrap_or_else(|| "chy/answers".into());
        let topic = format!("{}/{}", prefix.trim_end_matches('/'), uuid::Uuid::new_v4().simple());
        // With QoS 0: questions that fill the window of messages to confirm can't hold up the answers.
        let mut messages = self.subscribe(topic.clone()).qos(0).await?;
        // The task must not keep the connection open.
        messages.client = None;
        let open: Arc<Mutex<HashMap<Vec<u8>, oneshot::Sender<Message>>>> = Arc::default();
        let waiting = open.clone();
        let reading = tokio::spawn(async move {
            while let Some(message) = messages.next().await {
                let id = message.properties.correlation_data.as_deref().unwrap_or_default();
                let asked = lock(&waiting).remove(id);
                if let Some(asked) = asked {
                    let _ = asked.send(message);
                }
            }
        });
        *answers = Some(Answers { topic: topic.clone(), open: open.clone(), reading });
        Ok((topic, open))
    }
}

/// How a message got to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Sent {
    /// What the server said about it.
    pub reason: Reason,
}

impl Sent {
    /// Whether the server knows that nobody listens. Servers may not say so.
    pub fn nobody_listens(&self) -> bool {
        self.reason == Reason::NO_MATCHING_SUBSCRIBERS
    }
}

struct Out {
    publish: Result<Publish>,
    timeout: Option<Duration>,
}

impl Out {
    fn new(topic: impl Into<String>, data: impl IntoPayload) -> Self {
        let topic = topic.into();
        let publish = data.into_payload().and_then(|Payload { data, content_type }| {
            if !is_topic(&topic) {
                return Err(Error::internal(format!("`{topic}` is not a topic to send to: use parts with `/`, without `+` and `#`")));
            }
            let properties = Properties { content_type, ..Default::default() };
            Ok(Publish { dup: false, qos: QoS::AtLeastOnce, retain: false, topic, id: 0, properties, payload: data })
        });
        Self { publish, timeout: None }
    }

    fn change(&mut self, change: impl FnOnce(&mut Publish)) {
        if let Ok(publish) = &mut self.publish {
            change(publish);
        }
    }
}

macro_rules! message_options {
    () => {
        /// 0: once, perhaps lost. 1: confirmed, perhaps twice (the default). 2: exactly once.
        pub fn qos(mut self, qos: impl Into<QoS>) -> Self {
            self.out.change(|p| p.qos = qos.into());
            self
        }

        /// The server throws it away when it could not deliver it in this time. MQTT 5.
        pub fn expires(mut self, time: Duration) -> Self {
            self.out.change(|p| p.properties.message_expiry = Some(seconds(time)));
            self
        }

        /// Send an extra value along (a user property). MQTT 5.
        pub fn property(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
            self.out.change(|p| p.properties.user.push((name.into(), value.into())));
            self
        }

        /// Say what the data is, such as `text/csv`. MQTT 5.
        pub fn content_type(mut self, kind: impl Into<String>) -> Self {
            self.out.change(|p| p.properties.content_type = Some(kind.into()));
            self
        }

        /// How long to wait, if not as long as the connection's timeout.
        pub fn timeout(mut self, time: Duration) -> Self {
            self.out.timeout = Some(time);
            self
        }
    };
}

/// A message, sent when you `.await` it. From [`Client::publish`].
#[must_use = "a message is sent when you `.await` it"]
pub struct PublishMessage {
    client: Result<Client>,
    out: Out,
}

impl std::fmt::Debug for PublishMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PublishMessage").finish_non_exhaustive()
    }
}

impl PublishMessage {
    pub(crate) fn new(client: Result<Client>, topic: impl Into<String>, data: impl IntoPayload) -> Self {
        Self { client, out: Out::new(topic, data) }
    }

    message_options!();

    /// Let the server keep it: whoever subscribes later gets it at once.
    pub fn retain(mut self) -> Self {
        self.out.change(|p| p.retain = true);
        self
    }

    /// Ask for answers on this topic, for your own way of waiting for them. MQTT 5.
    pub fn response_topic(mut self, topic: impl Into<String>) -> Self {
        self.out.change(|p| p.properties.response_topic = Some(topic.into()));
        self
    }

    /// Say which question this belongs to. MQTT 5.
    pub fn correlation_data(mut self, data: impl Into<Option<Vec<u8>>>) -> Self {
        self.out.change(|p| p.properties.correlation_data = data.into());
        self
    }

    /// Put it in the buffer and go on. It is sent when there is a connection.
    /// Fails only when the buffer is full or the message can't be sent at all.
    pub fn later(self) -> Result<()> {
        let publish = checked(self.out.publish?)?;
        let client = self.client?;
        let inner = &client.inner;
        let place = inner.places.clone().try_acquire_owned().map_err(|_| {
            Error::unavailable(format!("{} messages wait for the MQTT server already: the buffer is full", inner.buffer))
        })?;
        let out = Outgoing { publish, done: None, since: tokio::time::Instant::now(), _place: place };
        client.command(Command::Publish(Box::new(out)))
    }
}

fn checked(publish: Publish) -> Result<Publish> {
    let answers = publish.properties.response_topic.as_deref();
    if !fits(&publish.properties) || answers.is_some_and(|t| !is_topic(t)) {
        return Err(Error::internal(format!("an extra value of the message for `{}` is too long or not allowed", publish.topic)));
    }
    Ok(publish)
}

async fn send(client: &Client, out: Out) -> Result<Sent> {
    let publish = checked(out.publish?)?;
    let topic = publish.topic.clone();
    let timeout = out.timeout.unwrap_or(client.inner.timeout);
    let work = async {
        let place = client.inner.places.clone().acquire_owned().await.map_err(|_| gone())?;
        let (done, wait) = oneshot::channel();
        let out = Outgoing { publish, done: Some(done), since: tokio::time::Instant::now(), _place: place };
        client.command(Command::Publish(Box::new(out)))?;
        wait.await.unwrap_or_else(|_| Err(client.why_ended()))
    };
    match tokio::time::timeout(timeout, work).await {
        Ok(result) => result,
        Err(_) => {
            let why = match &*client.inner.state.borrow() {
                State::Waiting(Some(why)) => format!(": {why}"),
                _ => String::new(),
            };
            Err(Error::unavailable(format!("the MQTT server did not confirm the message for `{topic}` in {timeout:?}{why}")))
        }
    }
}

impl IntoFuture for PublishMessage {
    type Output = Result<Sent>;
    type IntoFuture = BoxFuture<'static, Result<Sent>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move { send(&self.client?, self.out).await })
    }
}

/// A question, sent when you `.await` it. From [`Client::ask`].
#[must_use = "a question is sent when you `.await` it"]
pub struct Ask {
    client: Result<Client>,
    out: Out,
}

impl std::fmt::Debug for Ask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ask").finish_non_exhaustive()
    }
}

impl Ask {
    pub(crate) fn new(client: Result<Client>, topic: impl Into<String>, data: impl IntoPayload) -> Self {
        Self { client, out: Out::new(topic, data) }
    }

    message_options!();
}

/// Stops waiting for an answer.
struct Asked {
    id: Vec<u8>,
    open: Arc<Mutex<HashMap<Vec<u8>, oneshot::Sender<Message>>>>,
}

impl Drop for Asked {
    fn drop(&mut self) {
        lock(&self.open).remove(&self.id);
    }
}

impl IntoFuture for Ask {
    type Output = Result<Message>;
    type IntoFuture = BoxFuture<'static, Result<Message>>;

    fn into_future(self) -> Self::IntoFuture {
        let Self { client, mut out } = self;
        Box::pin(async move {
            let client = client?;
            let timeout = out.timeout.unwrap_or(client.inner.timeout);
            let (topic, open) = client.answers().await?;
            let id = uuid::Uuid::new_v4().as_bytes().to_vec();
            let (answer, wait) = oneshot::channel();
            lock(&open).insert(id.clone(), answer);
            let asked = Asked { id: id.clone(), open };
            out.change(|p| {
                p.properties.response_topic = Some(topic);
                p.properties.correlation_data = Some(id);
            });
            let name = out.publish.as_ref().map(|p| p.topic.clone()).unwrap_or_default();
            let all = async {
                if send(&client, out).await?.nobody_listens() {
                    return Err(Error::unavailable(format!("nobody answers `{name}`")));
                }
                wait.await.map_err(|_| gone())
            };
            let answer = tokio::time::timeout(timeout, all).await;
            drop(asked);
            answer.unwrap_or_else(|_| Err(Error::new(StatusCode::GATEWAY_TIMEOUT, format!("no answer to `{name}` in {timeout:?}"))))
        })
    }
}

/// A subscription, made when you `.await` it. From [`Client::subscribe`].
#[must_use = "`.await` it to subscribe"]
#[derive(Debug)]
pub struct Subscribe {
    client: Result<Client>,
    filter: Filter,
    group: Option<String>,
}

impl Subscribe {
    pub(crate) fn new(client: Result<Client>, path: String) -> Self {
        Self { client, filter: Filter { path, qos: QoS::AtLeastOnce, ..Default::default() }, group: None }
    }

    /// Receive messages with at most this QoS (1).
    pub fn qos(mut self, qos: impl Into<QoS>) -> Self {
        self.filter.qos = qos.into();
        self
    }

    /// Share the messages: each goes to one of the clients in this group.
    pub fn group(mut self, name: impl Into<String>) -> Self {
        self.group = Some(name.into());
        self
    }

    /// Leave out the messages this client sends itself. MQTT 5.
    pub fn no_local(mut self) -> Self {
        self.filter.no_local = true;
        self
    }

    /// Keep [`Message::retained`] as the sender set it. MQTT 5.
    pub fn retain_as_published(mut self) -> Self {
        self.filter.retain_as_published = true;
        self
    }

    /// Whether to get the messages the server kept (always). MQTT 5.
    pub fn retained(mut self, when: RetainHandling) -> Self {
        self.filter.retain_handling = when;
        self
    }
}

impl IntoFuture for Subscribe {
    type Output = Result<Messages>;
    type IntoFuture = BoxFuture<'static, Result<Messages>>;

    fn into_future(self) -> Self::IntoFuture {
        let Self { client, mut filter, group } = self;
        Box::pin(async move {
            let client = client?;
            if let Some(group) = group {
                filter.path = format!("$share/{group}/{}", filter.path);
            }
            // `home/{room}` works here too.
            if filter.path.contains('{') {
                filter.path = Topic::new(filter.path)?.filter().to_string();
            }
            let Some((group, _)) = crate::packet::good_filter(&filter.path) else {
                return Err(Error::internal(format!("`{}` can't be subscribed to: write it like `home/+/temperature` or `home/#`", filter.path)));
            };
            if group.is_some() && filter.no_local {
                return Err(Error::internal("a shared subscription can't leave out your own messages: remove `.no_local()`"));
            }
            let path = filter.path.clone();
            let (to, from) = mpsc::unbounded_channel();
            let waiting = Arc::new(AtomicUsize::new(0));
            let (done, wait) = oneshot::channel();
            client.command(Command::Subscribe { filter, listener: Listener { to, waiting: waiting.clone(), settled: false, fresh: true }, done })?;
            // Made first: when the wait is given up, it unsubscribes.
            let tell = client.inner.commands.downgrade();
            let messages = Messages { from, waiting, path: path.clone(), client: Some(client.clone()), tell };
            client.within(wait, || Error::unavailable(format!("the MQTT server did not confirm the subscription to `{path}`"))).await?;
            Ok(messages)
        })
    }
}

/// The messages of a subscription. Dropping it unsubscribes.
///
/// It is also a [`Stream`]. Messages are confirmed to the server when you get
/// them, and those you did not get when you drop it. To get a message again
/// after a crash, use [`Messages::next_with_receipt`]; to stop without losing
/// one, [`Messages::unsubscribe`].
pub struct Messages {
    from: mpsc::UnboundedReceiver<Delivery>,
    waiting: Arc<AtomicUsize>,
    path: String,
    client: Option<Client>,
    tell: mpsc::WeakUnboundedSender<Command>,
}

impl std::fmt::Debug for Messages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Messages").field("filter", &self.path).finish_non_exhaustive()
    }
}

impl Messages {
    /// Wait for the next message. `None` when the connection ended for good.
    pub async fn next(&mut self) -> Option<Message> {
        std::future::poll_fn(|cx| self.poll_message(cx)).await
    }

    /// Wait for the next message, and confirm it yourself by dropping the
    /// [`Receipt`] when the work is done: a program that crashes before gets a
    /// message with QoS 1 or 2 again. Don't keep receipts longer than that:
    /// MQTT confirms messages in the order they came, and the server sends no
    /// more than `receive_maximum` (100) that are not confirmed.
    pub async fn next_with_receipt(&mut self) -> Option<(Message, Receipt)> {
        std::future::poll_fn(|cx| self.poll_delivery(cx)).await.map(Delivery::split)
    }

    /// Ask the server to send no more. Messages that are on their way still
    /// come, then `next` gives `None`.
    pub fn unsubscribe(&self) {
        if let Some(tell) = self.tell.upgrade() {
            let _ = tell.send(Command::Leave(self.path.clone(), self.waiting.clone()));
        }
    }

    fn poll_message(&mut self, cx: &mut Context<'_>) -> Poll<Option<Message>> {
        self.poll_delivery(cx).map(|next| next.map(|delivery| delivery.message))
    }

    fn poll_delivery(&mut self, cx: &mut Context<'_>) -> Poll<Option<Delivery>> {
        let next = self.from.poll_recv(cx);
        if let Poll::Ready(Some(delivery)) = &next {
            if delivery.message.qos == QoS::AtMostOnce {
                self.waiting.fetch_sub(1, Ordering::Relaxed);
            }
        }
        next
    }
}

impl Stream for Messages {
    type Item = Message;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Message>> {
        self.poll_message(cx)
    }
}

impl Drop for Messages {
    fn drop(&mut self) {
        self.from.close();
        if let Some(tell) = self.tell.upgrade() {
            let _ = tell.send(Command::Gone(std::mem::take(&mut self.path)));
        }
    }
}

/// Runs a program's own client for code that has none, made from `MQTT_URL`.
pub(crate) fn from_env() -> Result<Client> {
    static CLIENT: OnceLock<Mutex<Option<Client>>> = OnceLock::new();
    let mut client = lock(CLIENT.get_or_init(Mutex::default));
    if let Some(client) = &*client {
        if !client.has_ended() {
            return Ok(client.clone());
        }
    }
    let Some(url) = chyabrung_core::config::env_value("MQTT_URL") else {
        return Err(Error::internal("no MQTT server is set: put `MQTT_URL=mqtt://127.0.0.1:1883` in .env, or add `.mqtt(...)` to your app"));
    };
    let new = Client::options(&url).start()?;
    *client = Some(new.clone());
    Ok(new)
}

