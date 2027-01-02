//! Several brokers that work as one.
//!
//! Each broker connects to each other one. They tell each other what their
//! clients listen to, pass on the messages for them, keep the same retained
//! messages, and hand over the session of a client that moves.

use super::hub::{Hub, Items, Origin, Shared};
use super::store::{ItemInfo, Msg, Saved};
use crate::client::lock;
use crate::login::same;
use crate::net::{dial, Tls, Wire};
use crate::packet::Reason;
use crate::url::Address;
use bytes::{BufMut, Bytes, BytesMut};
use chyabrung_core::{Error, Result};
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::time::Instant;

/// This broker as one of several that work as one.
///
/// ```no_run
/// # use chyabrung_mqtt::{Broker, Cluster};
/// let secret = std::env::var("MQTT_CLUSTER_SECRET").unwrap_or_default();
/// let cluster = Cluster::new("mqtt-1", "10.0.0.1:7883", secret).peer("10.0.0.2:7883").peer("10.0.0.3:7883");
/// Broker::new().listen("0.0.0.0:1883").cluster(cluster);
/// ```
///
/// All brokers need the same secret, and each must name all others. Every
/// message between them is signed with it; add [`Cluster::tls`] when others
/// can listen on the network between them. Their clocks must agree.
#[must_use = "add it to a broker: `Broker::new().cluster(...)`"]
#[derive(Clone)]
pub struct Cluster {
    name: String,
    listen: String,
    secret: String,
    peers: Vec<String>,
    tls: Option<Tls>,
    address: Option<String>,
    balance: bool,
}

impl std::fmt::Debug for Cluster {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cluster").field("name", &self.name).field("peers", &self.peers).finish_non_exhaustive()
    }
}

impl Cluster {
    /// The name of this broker, the address where the others reach it, and the
    /// secret they share (32 characters or more).
    pub fn new(name: impl Into<String>, listen: impl Into<String>, secret: impl Into<String>) -> Self {
        Self { name: name.into(), listen: listen.into(), secret: secret.into(), peers: Vec::new(), tls: None, address: None, balance: false }
    }

    /// Another broker. Its own address in the list does no harm.
    pub fn peer(mut self, address: impl Into<String>) -> Self {
        self.peers.push(address.into());
        self
    }

    /// Encrypt the connections between the brokers. Needs a certificate, and
    /// the authority to trust.
    pub fn tls(mut self, tls: Tls) -> Self {
        self.tls = Some(tls);
        self
    }

    /// Where clients reach this broker, and that new clients are sent to the
    /// broker with the fewest. Clients with MQTT 5 follow.
    pub fn balance(mut self, address: impl Into<String>) -> Self {
        self.address = Some(address.into());
        self.balance = true;
        self
    }
}

#[derive(Serialize, Deserialize)]
enum Note {
    /// What this broker's clients listen to.
    Routes { reset: bool, on: bool, list: Vec<(Option<String>, String)> },
    Publish { msg: Msg, shared: Vec<Shared> },
    Keep { msg: Msg },
    /// Give me this session: its client is here now.
    Take { request: u64, client: String, user: String, clean: bool },
    /// A message of a session that is given.
    Item { request: u64, client: String, info: ItemInfo, msg: Msg },
    Took { request: u64, client: String, session: Option<Saved>, refused: bool },
    /// The sessions of this broker and since when.
    Sessions { list: Vec<(String, u64)> },
    Load { clients: usize, address: Option<String> },
}

/// A note as bytes: its JSON, and the payload of its message.
type Frame = (Vec<u8>, Bytes);

struct Link {
    number: u64,
    to: mpsc::UnboundedSender<Frame>,
    bytes: Arc<AtomicUsize>,
}

struct Inbound {
    number: u64,
    routes: HashSet<(Option<String>, String)>,
}

struct Load {
    clients: usize,
    address: Option<String>,
    at: Instant,
}

type Given = (Option<Saved>, Items, bool);

/// The connections to the other brokers.
pub(crate) struct Mesh {
    config: Cluster,
    links: Mutex<HashMap<String, Link>>,
    inbound: Mutex<HashMap<String, Inbound>>,
    loads: Mutex<HashMap<String, Load>>,
    waiting: Mutex<HashMap<u64, mpsc::UnboundedSender<Given>>>,
    numbers: AtomicU64,
}

/// A broker that is this far behind is cut off.
const MOST_BEHIND: usize = 128 * 1024 * 1024;
const LONGEST: usize = 320 * 1024 * 1024;
const QUIET: Duration = Duration::from_secs(20);
const BEAT: Duration = Duration::from_secs(5);

fn sign(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).unwrap_or_else(|_| unreachable!("HMAC takes every key"));
    for part in parts {
        mac.update(&(part.len() as u64).to_be_bytes());
        mac.update(part);
    }
    mac.finalize().into_bytes().into()
}

fn random() -> [u8; 32] {
    let mut bytes = [0; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes
}

fn frame(note: &Note, payload: Bytes) -> Frame {
    (serde_json::to_vec(note).unwrap_or_default(), payload)
}

fn with_payload(mut msg: Msg, payload: Bytes) -> Arc<Msg> {
    msg.payload = payload;
    Arc::new(msg)
}

/// The frames of one direction, signed and counted, so that none can be
/// changed, left out or sent again.
struct Seal {
    key: [u8; 32],
    count: u64,
}

impl Seal {
    fn sign(&mut self, note: &[u8], payload: &[u8]) -> [u8; 32] {
        self.count += 1;
        sign(&self.key, &[&self.count.to_be_bytes(), note, payload])
    }

    async fn write(&mut self, to: &mut (impl AsyncWrite + Unpin), (note, payload): &Frame) -> std::io::Result<()> {
        let mut head = BytesMut::new();
        head.put_u32(note.len() as u32);
        head.put_u32(payload.len() as u32);
        head.put_slice(&self.sign(note, payload));
        to.write_all(&head).await?;
        to.write_all(note).await?;
        to.write_all(payload).await
    }

    async fn read(&mut self, from: &mut (impl AsyncRead + Unpin), longest: usize) -> std::io::Result<(Note, Bytes)> {
        let (note, payload) = (from.read_u32().await? as usize, from.read_u32().await? as usize);
        let mut mac = [0; 32];
        from.read_exact(&mut mac).await?;
        if note + payload > longest {
            return Err(std::io::Error::other("a message of another broker is too long"));
        }
        let mut data = Vec::new();
        from.take((note + payload) as u64).read_to_end(&mut data).await?;
        if data.len() != note + payload || !same(&mac, &self.sign(&data[..note], &data[note..])) {
            return Err(std::io::Error::other("a message of another broker is not signed right"));
        }
        let read = serde_json::from_slice(&data[..note]).map_err(std::io::Error::other)?;
        Ok((read, Bytes::copy_from_slice(&data[note..])))
    }
}

async fn write_text(to: &mut (impl AsyncWrite + Unpin), text: &[u8]) -> std::io::Result<()> {
    to.write_u8(text.len() as u8).await?;
    to.write_all(text).await
}

async fn read_text(from: &mut (impl AsyncRead + Unpin)) -> std::io::Result<Vec<u8>> {
    let mut text = vec![0; usize::from(from.read_u8().await?)];
    from.read_exact(&mut text).await?;
    Ok(text)
}

const HELLO: &[u8; 8] = b"CHYMESH1";

impl Mesh {
    pub(crate) fn new(config: Cluster) -> Result<Arc<Self>> {
        if config.secret.len() < 32 {
            return Err(Error::internal("the secret of an MQTT cluster needs 32 characters or more"));
        }
        if config.name.is_empty() || config.name.len() > 200 || config.peers.is_empty() {
            return Err(Error::internal("an MQTT cluster needs a name for this broker and the addresses of the others: `.peer(\"10.0.0.2:7883\")`"));
        }
        Ok(Arc::new(Self {
            config,
            links: Mutex::default(),
            inbound: Mutex::default(),
            loads: Mutex::default(),
            waiting: Mutex::default(),
            numbers: AtomicU64::new(0),
        }))
    }

    /// Listen for the other brokers and connect to them.
    pub(crate) async fn start(self: &Arc<Self>, hub: &Arc<Hub>) -> Result<()> {
        let address = &self.config.listen;
        let listener = TcpListener::bind(address).await;
        let listener = listener.map_err(|e| Error::internal(format!("the MQTT cluster can't use {address}: {e}")))?;
        let server = self.config.tls.as_ref().map(Tls::for_server).transpose()?;
        let (mesh, to) = (self.clone(), hub.clone());
        tokio::spawn(until_stop(hub.clone(), async move {
            // Strangers can't fill the memory before they showed the secret.
            let room = Arc::new(tokio::sync::Semaphore::new(64));
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                };
                let Ok(place) = room.clone().try_acquire_owned() else { continue };
                let (mesh, hub, server) = (mesh.clone(), to.clone(), server.clone());
                tokio::spawn(until_stop(hub.clone(), async move {
                    let _ = stream.set_nodelay(true);
                    let hello = async {
                        let mut wire: Wire = match server {
                            Some(config) => Box::new(tokio_rustls::TlsAcceptor::from(config).accept(stream).await?),
                            None => Box::new(stream),
                        };
                        let (name, seal) = mesh.greet(&mut wire, false).await?;
                        Ok::<_, std::io::Error>((wire, name, seal))
                    };
                    match tokio::time::timeout(Duration::from_secs(10), hello).await {
                        Ok(Ok((wire, name, seal))) => {
                            drop(place);
                            mesh.receive(&hub, wire, name, seal).await;
                        }
                        Ok(Err(e)) => tracing::warn!("another MQTT broker could not join: {e}"),
                        Err(_) => {}
                    }
                }));
            }
        }));
        for peer in self.config.peers.clone() {
            tokio::spawn(until_stop(hub.clone(), self.clone().keep_linked(hub.clone(), peer)));
        }
        Ok(())
    }

    /// Both sides show that they know the secret. Gives the name of the other.
    async fn greet(&self, wire: &mut Wire, dials: bool) -> std::io::Result<(String, Seal)> {
        let (secret, ours) = (self.config.secret.as_bytes(), random());
        let mut theirs = [0; 32];
        wire.write_all(HELLO).await?;
        wire.write_all(&ours).await?;
        write_text(wire, self.config.name.as_bytes()).await?;
        wire.flush().await?;
        let mut hello = [0; 8];
        wire.read_exact(&mut hello).await?;
        if &hello != HELLO {
            return Err(std::io::Error::other("it is not a broker of this cluster"));
        }
        wire.read_exact(&mut theirs).await?;
        let name = read_text(wire).await?;
        let prove = |dials: bool, by: &[u8], own: &[u8], other: &[u8]| sign(secret, &[if dials { b"dial" } else { b"hear" }, by, own, other]);
        // The one who calls shows it first: others learn nothing to guess with.
        if dials {
            wire.write_all(&prove(true, self.config.name.as_bytes(), &ours, &theirs)).await?;
            wire.flush().await?;
        }
        let mut proof = [0; 32];
        wire.read_exact(&mut proof).await?;
        if !same(&proof, &prove(!dials, &name, &theirs, &ours)) {
            return Err(std::io::Error::other("the secrets of the two MQTT brokers are not the same"));
        }
        if !dials {
            wire.write_all(&prove(false, self.config.name.as_bytes(), &ours, &theirs)).await?;
            wire.flush().await?;
        }
        let (dialer, hearer) = if dials { (ours, theirs) } else { (theirs, ours) };
        let name = String::from_utf8(name).map_err(std::io::Error::other)?;
        Ok((name, Seal { key: sign(secret, &[b"key", &dialer, &hearer]), count: 0 }))
    }

    async fn keep_linked(self: Arc<Self>, hub: Arc<Hub>, peer: String) {
        let mut wait = Duration::from_millis(200);
        let mut told = false;
        loop {
            let started = Instant::now();
            match self.link(&hub, &peer).await {
                Ok(true) => return,
                Ok(false) => tracing::warn!("the MQTT broker at {peer} is gone"),
                Err(e) if !told => tracing::warn!("the MQTT broker at {peer} can't be reached: {e}. Trying again"),
                Err(_) => {}
            }
            told = true;
            if started.elapsed() > Duration::from_secs(30) {
                wait = Duration::from_millis(200);
                told = false;
            }
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(BEAT);
        }
    }

    /// Send to another broker until the connection ends. `true`: it is this one.
    async fn link(&self, hub: &Hub, peer: &str) -> Result<bool> {
        let url = crate::url::Url::parse(&format!("{}://{peer}", if self.config.tls.is_some() { "mqtts" } else { "mqtt" }))?;
        let address: &Address = &url.addresses[0];
        let tls = self.config.tls.clone().unwrap_or_default();
        let hello = async {
            let mut wire = dial(address, &tls).await?;
            let (name, seal) = self.greet(&mut wire, true).await.map_err(|e| Error::unavailable(e.to_string()))?;
            Ok::<_, Error>((wire, name, seal))
        };
        let late = || Err(Error::unavailable("it does not answer"));
        let (wire, name, mut seal) = tokio::time::timeout(Duration::from_secs(10), hello).await.unwrap_or_else(|_| late())?;
        if name == self.config.name {
            return Ok(true);
        }
        tracing::info!("linked to the MQTT broker `{name}`");
        let (to, mut notes) = mpsc::unbounded_channel::<Frame>();
        let (number, bytes) = (self.numbers.fetch_add(1, Ordering::Relaxed) + 1, Arc::new(AtomicUsize::new(0)));
        hub.local_routes(|list| {
            lock(&self.links).insert(name.clone(), Link { number, to, bytes: bytes.clone() });
            self.say(&name, &Note::Routes { reset: true, on: true, list }, Bytes::new());
        });
        for msg in hub.all_kept() {
            self.say(&name, &Note::Keep { msg: (*msg).clone() }, msg.payload.clone());
        }
        self.say(&name, &Note::Sessions { list: hub.sessions_since() }, Bytes::new());
        let (mut read, mut write) = tokio::io::split(wire);
        let mut beat = tokio::time::interval(BEAT);
        let mut nothing = [0u8; 1];
        loop {
            let next = tokio::select! {
                next = notes.recv() => match next { Some(next) => next, None => break },
                _ = beat.tick() => {
                    let clients = hub.counters.clients.load(Ordering::Relaxed);
                    frame(&Note::Load { clients, address: self.config.address.clone() }, Bytes::new())
                }
                // The other side only reads here: this is the end.
                _ = read.read(&mut nothing) => break,
            };
            bytes.fetch_sub((next.0.len() + next.1.len()).min(bytes.load(Ordering::Relaxed)), Ordering::Relaxed);
            let sent = async {
                seal.write(&mut write, &next).await?;
                write.flush().await
            };
            if !matches!(tokio::time::timeout(QUIET, sent).await, Ok(Ok(()))) {
                break;
            }
        }
        let mut links = lock(&self.links);
        if links.get(&name).is_some_and(|l| l.number == number) {
            links.remove(&name);
        }
        Ok(false)
    }

    fn say(&self, node: &str, note: &Note, payload: Bytes) {
        let mut links = lock(&self.links);
        let Some(link) = links.get(node) else { return };
        let next = frame(note, payload);
        let behind = link.bytes.fetch_add(next.0.len() + next.1.len(), Ordering::Relaxed);
        if behind > MOST_BEHIND || link.to.send(next).is_err() {
            tracing::error!("the MQTT broker `{node}` is too slow: starting again with it");
            links.remove(node);
        }
    }

    fn say_all(&self, note: &Note, payload: &Bytes) {
        let nodes: Vec<String> = lock(&self.links).keys().cloned().collect();
        nodes.iter().for_each(|node| self.say(node, note, payload.clone()));
    }

    pub(crate) fn route(&self, on: bool, group: Option<String>, filter: String) {
        self.say_all(&Note::Routes { reset: false, on, list: vec![(group, filter)] }, &Bytes::new());
    }

    pub(crate) fn keep(&self, msg: &Arc<Msg>) {
        self.say_all(&Note::Keep { msg: (**msg).clone() }, &msg.payload);
    }

    pub(crate) fn publish(&self, node: &str, msg: &Arc<Msg>, shared: Vec<Shared>) {
        self.say(node, &Note::Publish { msg: (**msg).clone(), shared }, msg.payload.clone());
    }

    /// Where a new client should go instead, when this broker has many more.
    pub(crate) fn better_server(&self, clients: usize) -> Option<String> {
        if !self.config.balance {
            return None;
        }
        let loads = lock(&self.loads);
        let fresh = loads.values().filter(|l| l.at.elapsed() < QUIET && l.address.is_some());
        let least = fresh.min_by_key(|l| l.clients)?;
        (clients > least.clients + least.clients / 5 + 10).then(|| least.address.clone()).flatten()
    }

    /// Bring the session of a client here, from wherever it is.
    pub(crate) async fn fetch(&self, hub: &Hub, client: &str, user: &str, clean: bool) -> Result<(), Reason> {
        let nodes: Vec<String> = lock(&self.links).keys().cloned().collect();
        if nodes.is_empty() {
            return Ok(());
        }
        let request = self.numbers.fetch_add(1, Ordering::Relaxed) + 1;
        let (tell, mut given) = mpsc::unbounded_channel();
        lock(&self.waiting).insert(request, tell);
        for node in &nodes {
            self.say(node, &Note::Take { request, client: client.into(), user: user.into(), clean }, Bytes::new());
        }
        let mut refused = false;
        let all = async {
            for _ in 0..nodes.len() {
                let Some((session, items, no)) = given.recv().await else { break };
                refused |= no;
                if let Some(session) = session {
                    hub.merge(client, session, items);
                }
            }
        };
        // A broker that just died does not hold up its clients for long.
        let _ = tokio::time::timeout(Duration::from_secs(3), all).await;
        lock(&self.waiting).remove(&request);
        if refused { Err(Reason::BAD_CLIENT_ID) } else { Ok(()) }
    }

    fn give(&self, node: &str, request: u64, client: String, given: Option<(Saved, Items)>, refused: bool) {
        let mut session = None;
        if let Some((saved, items)) = given {
            for (info, msg) in items {
                self.say(node, &Note::Item { request, client: client.clone(), info, msg: (*msg).clone() }, msg.payload.clone());
            }
            session = Some(saved);
        }
        self.say(node, &Note::Took { request, client, session, refused }, Bytes::new());
    }

    /// Hear from another broker until the connection ends.
    async fn receive(&self, hub: &Hub, mut wire: Wire, node: String, mut seal: Seal) {
        if node == self.config.name {
            return;
        }
        let number = self.numbers.fetch_add(1, Ordering::Relaxed) + 1;
        let old = lock(&self.inbound).insert(node.clone(), Inbound { number, routes: HashSet::new() });
        self.forget_routes(hub, &node, old);
        let mut items: HashMap<(u64, String), Items> = HashMap::new();
        loop {
            let (note, payload) = match tokio::time::timeout(QUIET, seal.read(&mut wire, LONGEST)).await {
                Ok(Ok(next)) => next,
                Ok(Err(e)) => {
                    tracing::warn!("the MQTT broker `{node}` is gone: {e}");
                    break;
                }
                Err(_) => {
                    tracing::warn!("the MQTT broker `{node}` does not answer any more");
                    break;
                }
            };
            if lock(&self.inbound).get(&node).is_none_or(|i| i.number != number) {
                // It connected again already.
                return;
            }
            match note {
                Note::Routes { reset, on, list } => {
                    if reset {
                        let old = lock(&self.inbound).insert(node.clone(), Inbound { number, routes: HashSet::new() });
                        self.forget_routes(hub, &node, old);
                    }
                    for (group, filter) in list {
                        if let Some(inbound) = lock(&self.inbound).get_mut(&node) {
                            let route = (group.clone(), filter.clone());
                            let _ = if on { inbound.routes.insert(route) } else { inbound.routes.remove(&route) };
                        }
                        hub.node_route(&node, on, group, &filter);
                    }
                }
                Note::Publish { msg, shared } => {
                    let msg = Msg { payload, ..msg };
                    let _ = hub.accept(msg, Origin::Node(&shared));
                }
                Note::Keep { msg } => {
                    let _ = hub.keep(&with_payload(msg, payload), true);
                }
                Note::Take { request, client, user, clean } => match hub.hand_over(&client, &user, clean) {
                    Ok(given) => self.give(&node, request, client, given, false),
                    Err(_) => self.give(&node, request, client, None, true),
                },
                Note::Item { request, client, info, msg } => {
                    items.entry((request, client)).or_default().push((info, with_payload(msg, payload)));
                }
                Note::Took { request, client, session, refused } => {
                    let items = items.remove(&(request, client.clone())).unwrap_or_default();
                    let asked = lock(&self.waiting).get(&request).cloned();
                    match (asked, session) {
                        (Some(asked), session) => drop(asked.send((session, items, refused))),
                        // It came too late, or nobody asked: the client may be here, or come later.
                        (None, Some(session)) => hub.merge(&client, session, items),
                        (None, None) => {}
                    }
                }
                Note::Sessions { list } => {
                    // A session can be at two brokers when they lost each other: the newer one gets all.
                    let ours: HashMap<String, u64> = hub.sessions_since().into_iter().collect();
                    for (client, since) in list {
                        if ours.get(&client).is_some_and(|our| *our < since) {
                            let user = hub.user_of(&client).unwrap_or_default();
                            if let Ok(given @ Some(_)) = hub.hand_over(&client, &user, false) {
                                self.give(&node, 0, client, given, false);
                            }
                        }
                    }
                }
                Note::Load { clients, address } => {
                    lock(&self.loads).insert(node.clone(), Load { clients, address, at: Instant::now() });
                }
            }
        }
        let mut inbound = lock(&self.inbound);
        if inbound.get(&node).is_some_and(|i| i.number == number) {
            let old = inbound.remove(&node);
            drop(inbound);
            lock(&self.loads).remove(&node);
            self.forget_routes(hub, &node, old);
        }
    }

    fn forget_routes(&self, hub: &Hub, node: &str, old: Option<Inbound>) {
        for (group, filter) in old.map(|o| o.routes).unwrap_or_default() {
            hub.node_route(node, false, group, &filter);
        }
    }

    pub(crate) fn nodes(&self) -> Vec<String> {
        let mut nodes: Vec<String> = lock(&self.links).keys().cloned().collect();
        nodes.sort();
        nodes
    }
}

/// Run something until the broker stops.
pub(crate) async fn until_stop(hub: Arc<Hub>, work: impl std::future::Future<Output = ()>) {
    let mut stop = hub.stop.subscribe();
    tokio::select! {
        () = work => {}
        () = async { drop(stop.wait_for(|stop| *stop).await) } => {}
    }
}
