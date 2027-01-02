//! A broker: the server that MQTT clients connect to.

mod access;
mod bridge;
mod cluster;
mod hub;
mod proxy;
mod serve;
mod store;

#[cfg(feature = "auth")]
pub use access::JwtLogin;
pub use access::{Account, Action, Audit, ConnectedClient, Login, OAuthLogin, Password, Visitor};
pub use bridge::Bridge;
pub use cluster::Cluster;

use crate::client::{lock, Client, Options};
use crate::login::ServerMethod;
use crate::message::{IntoPayload, Message, Payload};
use crate::net::{accept_web, from_app_socket, Certificate, Tls, Wire};
use crate::packet::{QoS, Reason};
use crate::topic::{is_filter, is_topic};
use access::{Accounts, Guard, Net};
use chyabrung_core::{Error, Result};
use cluster::{until_stop, Mesh};
use hub::{Hub, Origin};
use serve::{serve, Peer};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use store::{Msg, Store};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

type Rule = Box<dyn Fn(&ConnectedClient, Action, &str) -> bool + Send + Sync>;
type MessageFilter = Box<dyn Fn(&ConnectedClient, Message) -> Option<Message> + Send + Sync>;
type Hear = Box<dyn Fn(&Audit) + Send + Sync>;
type AccountOf = Box<dyn Fn(&str, &Visitor) -> Result<Account> + Send + Sync>;

/// The parts of a [`Broker`] that its connections look at.
pub(crate) struct Settings {
    logins: Vec<Box<dyn Login>>,
    anonymous: Option<Account>,
    methods: Vec<(Box<dyn ServerMethod>, AccountOf)>,
    rules: Vec<Rule>,
    filters: Vec<MessageFilter>,
    audit: Vec<Hear>,
    max_clients: usize,
    max_clients_per_account: Option<usize>,
    max_sessions: usize,
    max_session: u32,
    max_subscriptions: usize,
    max_queued: usize,
    max_queued_bytes: usize,
    max_retained: usize,
    max_retained_bytes: usize,
    max_packet_size: usize,
    max_inflight: usize,
    max_keep_alive: u16,
    receive_maximum: u16,
    max_qos: QoS,
    retain: bool,
    wildcards: bool,
    shared: bool,
    rate: Option<u32>,
    login_timeout: Duration,
    answers: String,
    cluster: bool,
}

/// Which addresses may connect, and who speaks for others.
struct Doors {
    allow: Vec<Net>,
    block: Vec<Net>,
    proxies: Vec<Net>,
    origins: Vec<String>,
}

impl Doors {
    fn let_in(&self, hub: &Hub, ip: IpAddr) -> bool {
        let has = |nets: &[Net]| nets.iter().any(|n| n.has(ip));
        let allowed = (self.allow.is_empty() || has(&self.allow)) && !has(&self.block);
        let mut guard = lock(&hub.guard);
        allowed && !guard.is_locked_out(ip) && guard.connects(ip)
    }
}

struct Listen {
    address: String,
    tls: Option<Tls>,
    web: bool,
}

/// An MQTT broker for 3.1.1 and 5, in your program.
///
/// ```no_run
/// # use chyabrung_mqtt::{Account, Broker};
/// # async fn run() -> chyabrung_core::Result<()> {
/// let broker = Broker::new()
///     .listen("0.0.0.0:1883")
///     .account(Account::new("sensor").password("secret").publish("home/{client}/#"))
///     .store("storage/mqtt")
///     .start()
///     .await?;
/// # Ok(()) }
/// ```
///
/// Without a login it only listens on `127.0.0.1`, and lets everybody there in.
#[must_use = "start it: `.start().await?`"]
pub struct Broker {
    listen: Vec<Listen>,
    settings: Settings,
    accounts: Accounts,
    doors: Doors,
    guard: (u32, Duration, Option<u32>),
    folder: Option<PathBuf>,
    cluster: Option<Cluster>,
    bridges: Vec<Bridge>,
    problem: Option<Error>,
}

impl std::fmt::Debug for Broker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let listen: Vec<&str> = self.listen.iter().map(|l| l.address.as_str()).collect();
        f.debug_struct("Broker").field("listen", &listen).finish_non_exhaustive()
    }
}

impl Default for Broker {
    fn default() -> Self {
        Self::new()
    }
}

impl Broker {
    /// A broker with careful limits.
    pub fn new() -> Self {
        let settings = Settings {
            logins: Vec::new(),
            anonymous: None,
            methods: Vec::new(),
            rules: Vec::new(),
            filters: Vec::new(),
            audit: Vec::new(),
            max_clients: 10_000,
            max_clients_per_account: None,
            max_sessions: 100_000,
            max_session: 7 * 86_400,
            max_subscriptions: 1000,
            max_queued: 1000,
            max_queued_bytes: 16 * 1024 * 1024,
            max_retained: 100_000,
            max_retained_bytes: 256 * 1024 * 1024,
            max_packet_size: 1024 * 1024,
            max_inflight: 100,
            max_keep_alive: 1200,
            receive_maximum: 100,
            max_qos: QoS::ExactlyOnce,
            retain: true,
            wildcards: true,
            shared: true,
            rate: None,
            login_timeout: Duration::from_secs(10),
            answers: "answers".into(),
            cluster: false,
        };
        Self {
            listen: Vec::new(),
            settings,
            accounts: Accounts::default(),
            doors: Doors { allow: Vec::new(), block: Vec::new(), proxies: Vec::new(), origins: Vec::new() },
            guard: (10, Duration::from_secs(15 * 60), None),
            folder: None,
            cluster: None,
            bridges: Vec::new(),
            problem: None,
        }
    }

    fn door(mut self, address: impl Into<String>, tls: Option<Tls>, web: bool) -> Self {
        self.listen.push(Listen { address: address.into(), tls, web });
        self
    }

    /// Listen for clients on this address, such as `127.0.0.1:1883`.
    pub fn listen(self, address: impl Into<String>) -> Self {
        self.door(address, None, false)
    }

    /// Listen for encrypted connections (`mqtts://`), usually on port 8883.
    pub fn listen_tls(self, address: impl Into<String>, tls: Tls) -> Self {
        self.door(address, Some(tls), false)
    }

    /// Listen for WebSockets (`ws://`), for clients in a browser.
    pub fn listen_web(self, address: impl Into<String>) -> Self {
        self.door(address, None, true)
    }

    /// Listen for encrypted WebSockets (`wss://`).
    pub fn listen_web_tls(self, address: impl Into<String>, tls: Tls) -> Self {
        self.door(address, Some(tls), true)
    }

    // ---- who may come in -----------------------------------------------

    /// Somebody who may connect, with a password.
    pub fn account(mut self, account: Account) -> Self {
        self.accounts.0.insert(account.name.clone(), account);
        self
    }

    /// Decide yourself who may connect:
    ///
    /// ```
    /// # use chyabrung_mqtt::{Account, Broker, Visitor};
    /// Broker::new().login(|visitor: Visitor| async move {
    ///     let device = visitor.token()?.to_string(); // look it up in your database
    ///     Ok(Account::new(device).topics("devices/{user}/#"))
    /// });
    /// ```
    ///
    /// Several are asked one after another, until one says yes.
    pub fn login(mut self, login: impl Login) -> Self {
        self.settings.logins.push(Box::new(login));
        self
    }

    /// Offer a login over several steps, such as [`Scram`](crate::Scram), and
    /// say what its users may do.
    pub fn method(
        mut self,
        method: impl ServerMethod,
        account: impl Fn(&str, &Visitor) -> Result<Account> + Send + Sync + 'static,
    ) -> Self {
        self.settings.methods.push((Box::new(method), Box::new(account)));
        self
    }

    /// Let in clients without a name and password, with these rights.
    pub fn anonymous(mut self, account: Account) -> Self {
        self.settings.anonymous = Some(account);
        self
    }

    fn nets(&mut self, list: impl IntoIterator<Item = impl AsRef<str>>) -> Vec<Net> {
        let mut nets = Vec::new();
        for net in list {
            match Net::parse(net.as_ref()) {
                Ok(net) => nets.push(net),
                Err(e) => drop(self.problem.get_or_insert(e)),
            }
        }
        nets
    }

    /// Only these addresses may connect: `["10.0.0.0/8", "192.168.1.7"]`.
    pub fn allow_ips(mut self, list: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        let nets = self.nets(list);
        self.doors.allow.extend(nets);
        self
    }

    /// These addresses may not connect.
    pub fn block_ips(mut self, list: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        let nets = self.nets(list);
        self.doors.block.extend(nets);
        self
    }

    /// The addresses of load balancers that send the PROXY protocol, so that
    /// the broker knows the real address of each client.
    pub fn behind_proxy(mut self, list: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        let nets = self.nets(list);
        self.doors.proxies.extend(nets);
        self
    }

    /// Let web pages of this site connect, such as `https://app.example.com`.
    /// Pages on the same host as the broker always may.
    pub fn allow_origin(mut self, origin: impl Into<String>) -> Self {
        self.doors.origins.push(origin.into());
        self
    }

    /// After so many wrong logins an address has to wait this long (10, 15 minutes).
    pub fn lock_out(mut self, tries: u32, time: Duration) -> Self {
        (self.guard.0, self.guard.1) = (tries, time);
        self
    }

    /// How many new connections an address may make in a minute.
    pub fn connections_per_minute(mut self, count: u32) -> Self {
        self.guard.2 = Some(count);
        self
    }

    // ---- what they may do ----------------------------------------------

    /// One more check for every topic a client uses. All of them must say `true`.
    pub fn rule(mut self, rule: impl Fn(&ConnectedClient, Action, &str) -> bool + Send + Sync + 'static) -> Self {
        self.settings.rules.push(Box::new(rule));
        self
    }

    /// Change each message that clients send, or stop it with `None`.
    pub fn filter(mut self, filter: impl Fn(&ConnectedClient, Message) -> Option<Message> + Send + Sync + 'static) -> Self {
        self.settings.filters.push(Box::new(filter));
        self
    }

    /// Hear what happens: who connects, who is refused, who wants too much.
    /// It is also logged, as `chyabrung::mqtt`.
    pub fn on_event(mut self, hear: impl Fn(&Audit) + Send + Sync + 'static) -> Self {
        self.settings.audit.push(Box::new(hear));
        self
    }

    // ---- limits --------------------------------------------------------

    /// How many clients may be connected (10,000).
    pub fn max_clients(mut self, count: usize) -> Self {
        self.settings.max_clients = count;
        self
    }

    /// How many clients may be connected with the same account.
    pub fn max_clients_per_account(mut self, count: usize) -> Self {
        self.settings.max_clients_per_account = Some(count);
        self
    }

    /// The largest packet, in bytes (1 MiB).
    pub fn max_packet_size(mut self, bytes: u32) -> Self {
        self.settings.max_packet_size = (bytes as usize).clamp(1024, 268_435_455);
        self
    }

    /// How many messages each client may send in a second. Faster ones are slowed down.
    pub fn messages_per_second(mut self, count: u32) -> Self {
        self.settings.rate = Some(count.max(1));
        self
    }

    /// How many messages may wait for one client, and how many bytes (1000, 16 MiB).
    /// What is more is thrown away.
    pub fn max_queued(mut self, count: usize, bytes: usize) -> Self {
        (self.settings.max_queued, self.settings.max_queued_bytes) = (count.max(1), bytes.max(1024));
        self
    }

    /// How many topics may have a retained message, and their bytes (100,000, 256 MiB).
    pub fn max_retained(mut self, count: usize, bytes: usize) -> Self {
        (self.settings.max_retained, self.settings.max_retained_bytes) = (count, bytes);
        self
    }

    /// How many topics a client may subscribe to (1000).
    pub fn max_subscriptions(mut self, count: usize) -> Self {
        self.settings.max_subscriptions = count;
        self
    }

    /// The longest time a session is kept for a client that is away (7 days).
    pub fn max_session(mut self, time: Duration) -> Self {
        self.settings.max_session = crate::client::seconds(time);
        self
    }

    /// How many messages a client may send before they are confirmed (100).
    pub fn receive_maximum(mut self, count: u16) -> Self {
        self.settings.receive_maximum = count.max(1);
        self
    }

    /// The highest QoS that is offered (2).
    pub fn max_qos(mut self, qos: impl Into<QoS>) -> Self {
        self.settings.max_qos = qos.into();
        self
    }

    /// Don't keep retained messages.
    pub fn without_retain(mut self) -> Self {
        self.settings.retain = false;
        self
    }

    /// Don't allow `+` and `#` in subscriptions.
    pub fn without_wildcards(mut self) -> Self {
        self.settings.wildcards = false;
        self
    }

    /// Don't allow `$share/...` subscriptions.
    pub fn without_shared_subscriptions(mut self) -> Self {
        self.settings.shared = false;
        self
    }

    // ---- more than one run, more than one broker -------------------------

    /// Keep retained messages, sessions and what waits for them in this
    /// folder. Messages with QoS 1 and 2 are confirmed when they are on the disk.
    pub fn store(mut self, folder: impl Into<PathBuf>) -> Self {
        self.folder = Some(folder.into());
        self
    }

    /// Work as one with other brokers.
    pub fn cluster(mut self, cluster: Cluster) -> Self {
        self.cluster = Some(cluster);
        self
    }

    /// Pass messages to another broker and take some from it.
    pub fn bridge(mut self, bridge: Bridge) -> Self {
        self.bridges.push(bridge);
        self
    }

    /// Start it. It runs until [`RunningBroker::stop`].
    pub async fn start(mut self) -> Result<RunningBroker> {
        if let Some(problem) = self.problem.take() {
            return Err(problem);
        }
        for bridge in &self.bridges {
            bridge.check()?;
        }
        if !self.accounts.0.is_empty() {
            self.settings.logins.insert(0, Box::new(std::mem::take(&mut self.accounts)));
        }
        let mut doors = Vec::new();
        for Listen { address, tls, web } in std::mem::take(&mut self.listen) {
            let listener = TcpListener::bind(&address).await;
            let listener = listener.map_err(|e| Error::internal(format!("the MQTT broker can't use {address}: {e}")))?;
            let server = tls.as_ref().map(Tls::for_server).transpose()?;
            let at = listener.local_addr().map_err(Error::from_err)?;
            doors.push((listener, at, tls.zip(server), web));
        }
        let open = self.settings.logins.is_empty() && self.settings.methods.is_empty() && self.settings.anonymous.is_none();
        if open {
            if let Some((_, at, ..)) = doors.iter().find(|(_, at, ..)| !at.ip().is_loopback()) {
                return Err(Error::internal(format!(
                    "the MQTT broker on {at} can be reached by others, but anybody could log in: add `.account(...)` or `.login(...)`, or allow it with `.anonymous(Account::new(\"guest\").topics(\"public/#\"))`"
                )));
            }
            self.settings.anonymous = Some(Account::new("").full_access());
        }
        for (_, at, tls, _) in &doors {
            if tls.is_none() && !at.ip().is_loopback() && !self.settings.logins.is_empty() {
                tracing::warn!("MQTT on {at} is not encrypted: passwords can be read on the way. Use `.listen_tls(...)` outside of a network you trust");
            }
        }
        let mesh = self.cluster.take().map(Mesh::new).transpose()?;
        self.settings.cluster = mesh.is_some();
        let most = self.settings.max_clients;
        let store = match self.folder.take() {
            Some(folder) => Some(tokio::task::spawn_blocking(move || Store::open(&folder)).await.map_err(Error::from_err)??),
            None => None,
        };
        let guard = Guard::new(self.guard.0, self.guard.1, self.guard.2);
        let hub = Hub::new(self.settings, store, guard);
        if let Some(mesh) = &mesh {
            let _ = hub.cluster.set(mesh.clone());
            mesh.start(&hub).await?;
        }
        let rules = Arc::new(self.doors);
        let addresses = doors.iter().map(|d| d.1).collect();
        let inner = Inner { hub: hub.clone(), rules: rules.clone(), id: uuid::Uuid::new_v4().simple().to_string(), addresses };
        let running = RunningBroker { inner: Arc::new(inner) };
        // Connections that did not log in yet count too.
        let room = Arc::new(Semaphore::new((most + 1000).min(Semaphore::MAX_PERMITS)));
        for (listener, at, tls, web) in doors {
            tracing::info!("▐╳╳▌ MQTT broker on {}://{at}", ["mqtt", "mqtts", "ws", "wss"][usize::from(tls.is_some()) + 2 * usize::from(web)]);
            let door = Door { hub: hub.clone(), rules: rules.clone(), room: room.clone(), web };
            tokio::spawn(until_stop(hub.clone(), door.open(listener, tls)));
        }
        let tidy = hub.clone();
        tokio::spawn(until_stop(hub.clone(), async move {
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            let mut seconds = 0u64;
            loop {
                tick.tick().await;
                seconds += 1;
                tidy.tidy(!seconds.is_multiple_of(60));
            }
        }));
        for bridge in self.bridges {
            bridge.start(&running)?;
        }
        Ok(running)
    }
}

type Encrypted = (Tls, Arc<rustls::ServerConfig>);

#[derive(Clone)]
struct Door {
    hub: Arc<Hub>,
    rules: Arc<Doors>,
    room: Arc<Semaphore>,
    web: bool,
}

/// New certificates are read this often, so that they can be renewed without a restart.
const CERTIFICATES: Duration = Duration::from_secs(3600);

impl Door {
    async fn open(self, listener: TcpListener, mut tls: Option<Encrypted>) {
        let mut read = tokio::time::Instant::now();
        loop {
            let (stream, from) = match listener.accept().await {
                Ok(accepted) => accepted,
                Err(e) => {
                    // Often too many open files: it gets better when some are closed.
                    tracing::warn!("an MQTT connection failed: {e}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            };
            if let Some((files, config)) = tls.as_mut().filter(|_| read.elapsed() > CERTIFICATES) {
                read = tokio::time::Instant::now();
                match files.for_server() {
                    Ok(new) => *config = new,
                    Err(e) => tracing::error!("the MQTT broker goes on with its old certificate: {}", e.message()),
                }
            }
            let Ok(place) = self.room.clone().try_acquire_owned() else {
                tracing::warn!("too many MQTT connections: one was closed");
                continue;
            };
            let (door, config) = (self.clone(), tls.as_ref().map(|t| t.1.clone()));
            tokio::spawn(async move {
                let _place = place;
                let time = door.hub.settings.login_timeout;
                let opened = tokio::time::timeout(time, door.enter(stream, from, config)).await;
                if let Ok(Ok(Some((wire, peer)))) = opened {
                    serve(door.hub.clone(), wire, peer).await;
                }
            });
        }
    }

    async fn enter(
        &self,
        mut stream: TcpStream,
        from: SocketAddr,
        tls: Option<Arc<rustls::ServerConfig>>,
    ) -> std::io::Result<Option<(Wire, Peer)>> {
        let _ = stream.set_nodelay(true);
        let mut ip = from.ip().to_canonical();
        if self.rules.proxies.iter().any(|n| n.has(ip)) {
            let Some(real) = proxy::client_ip(&mut stream).await? else { return Ok(None) };
            ip = real.to_canonical();
        }
        if !self.rules.let_in(&self.hub, ip) {
            return Ok(None);
        }
        let mut peer = Peer { ip, encrypted: tls.is_some(), certificate: None, inside: false };
        let mut wire: Wire = match tls {
            Some(config) => {
                let stream = tokio_rustls::TlsAcceptor::from(config).accept(stream).await?;
                let shown = stream.get_ref().1.peer_certificates().and_then(|c| c.first());
                peer.certificate = shown.and_then(|c| Certificate::read(c));
                Box::new(stream)
            }
            None => Box::new(stream),
        };
        if self.web {
            let rules = self.rules.clone();
            let allowed = move |origin: &str, host: &str| {
                let same = |a: &str, b: &str| a.trim_end_matches('/').eq_ignore_ascii_case(b.trim_end_matches('/'));
                host_of(origin).is_some_and(|o| Some(o) == host_of(host)) || rules.origins.iter().any(|o| same(o, origin))
            };
            wire = accept_web(wire, allowed).await.map_err(std::io::Error::other)?;
        }
        Ok(Some((wire, peer)))
    }
}

/// The host of `https://app.example.com:8443` or `app.example.com:80`.
fn host_of(text: &str) -> Option<String> {
    let rest = text.split_once("://").map_or(text, |(_, rest)| rest).split('/').next()?;
    let host = match rest.strip_prefix('[') {
        Some(six) => six.split(']').next()?,
        None => rest.split(':').next()?,
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

struct Inner {
    hub: Arc<Hub>,
    rules: Arc<Doors>,
    id: String,
    addresses: Vec<SocketAddr>,
}

/// A broker that runs. Cheap to clone. It goes on when this is dropped.
#[derive(Clone)]
pub struct RunningBroker {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for RunningBroker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunningBroker").field("addresses", &self.inner.addresses).finish_non_exhaustive()
    }
}

/// What a broker is doing.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[non_exhaustive]
pub struct Stats {
    /// Clients that are connected.
    pub clients: usize,
    /// Sessions, also of clients that are away.
    pub sessions: usize,
    /// Subscriptions of all clients.
    pub subscriptions: usize,
    /// Topics with a retained message.
    pub retained: usize,
    /// Messages that arrived since the start.
    pub received: u64,
    /// Messages that were sent since the start.
    pub sent: u64,
    /// Messages that could not be delivered: a queue was full or a client takes only smaller ones.
    pub dropped: u64,
    /// The other brokers of the cluster that are there.
    pub cluster: Vec<String>,
}

impl RunningBroker {
    pub(crate) fn id(&self) -> &str {
        &self.inner.id
    }

    /// The addresses it listens on.
    pub fn addresses(&self) -> &[SocketAddr] {
        &self.inner.addresses
    }

    /// A client inside this program. It needs no login and no network.
    pub async fn client(&self) -> Result<Client> {
        self.options().connect().await
    }

    /// Like [`RunningBroker::client`], with more options.
    pub fn options(&self) -> Options {
        let hub = self.inner.hub.clone();
        Options::inside(Arc::new(move || {
            let (ours, theirs) = tokio::io::duplex(256 * 1024);
            tokio::spawn(serve(hub.clone(), Box::new(theirs), Peer::inside()));
            Box::new(ours)
        }))
        .max_packet_size(self.inner.hub.settings.max_packet_size as u32)
    }

    /// Send a message to everybody who listens, without waiting for them.
    pub fn publish(&self, topic: impl Into<String>, data: impl IntoPayload, retain: bool) -> Result<()> {
        let (topic, Payload { data, content_type }) = (topic.into(), data.into_payload()?);
        if !is_topic(&topic) {
            return Err(Error::internal(format!("`{topic}` is not a topic to send to")));
        }
        let properties = crate::Properties { content_type, ..Default::default() };
        let msg = Msg { topic, payload: data, qos: QoS::AtLeastOnce, retain, properties, expires: None, at: hub::now() };
        let sent = self.inner.hub.accept(msg, Origin::Client(""));
        sent.map(drop).map_err(|reason| Error::unavailable(format!("the broker refused the message: {}", reason.text())))
    }

    /// The topics with a retained message that `filter` covers, in order.
    pub fn topics(&self, filter: &str) -> Vec<String> {
        let mut topics: Vec<String> = match is_filter(filter) {
            true => self.inner.hub.kept(filter).iter().map(|m| m.topic.clone()).collect(),
            false => Vec::new(),
        };
        topics.sort();
        topics
    }

    /// The retained message of a topic.
    pub fn retained(&self, topic: &str) -> Option<Message> {
        let msg = is_topic(topic).then(|| self.inner.hub.kept(topic).pop()).flatten()?;
        Some(Message {
            topic: msg.topic.clone(),
            data: msg.payload.clone(),
            qos: msg.qos,
            retained: true,
            again: false,
            properties: msg.properties.clone(),
        })
    }

    /// Forget the retained messages that `filter` covers. Gives how many.
    pub fn clear(&self, filter: &str) -> Result<usize> {
        let topics = self.topics(filter);
        for topic in &topics {
            self.publish(topic, "", true)?;
        }
        Ok(topics.len())
    }

    /// The clients that are connected.
    pub fn clients(&self) -> Vec<ConnectedClient> {
        self.inner.hub.clients()
    }

    /// End the connection of a client. `false` when it is not connected.
    pub fn disconnect(&self, client_id: &str) -> bool {
        self.inner.hub.kick(client_id, Reason::ADMINISTRATIVE)
    }

    /// What the broker is doing.
    pub fn stats(&self) -> Stats {
        let hub = &self.inner.hub;
        let (retained, subscriptions) = hub.counts();
        Stats {
            clients: hub.counters.clients.load(Ordering::Relaxed),
            sessions: hub.session_count(),
            subscriptions,
            retained,
            received: hub.counters.received.load(Ordering::Relaxed),
            sent: hub.counters.sent.load(Ordering::Relaxed),
            dropped: hub.counters.dropped.load(Ordering::Relaxed),
            cluster: hub.cluster.get().map(|c| c.nodes()).unwrap_or_default(),
        }
    }

    /// Take a WebSocket of the app's own routes as a client.
    pub(crate) fn serve_socket(&self, socket: chyabrung_ws::WebSocket, ip: IpAddr) -> impl std::future::Future<Output = ()> {
        serve(self.inner.hub.clone(), from_app_socket(socket), Peer { ip, encrypted: false, certificate: None, inside: false })
    }

    /// Whether this address may connect now. Counts as a connection.
    pub(crate) fn lets_in(&self, ip: IpAddr) -> bool {
        self.inner.rules.let_in(&self.inner.hub, ip)
    }

    /// Say goodbye to all clients, save what is left, and stop.
    pub async fn stop(&self) {
        let hub = &self.inner.hub;
        hub.stop.send_replace(true);
        let all_gone = async {
            while hub.counters.clients.load(Ordering::Relaxed) > 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(5), all_gone).await;
        if let Some(store) = &hub.store {
            let _ = tokio::time::timeout(Duration::from_secs(10), store.safe(store.last())).await;
        }
    }
}
