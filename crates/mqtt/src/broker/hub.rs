//! The heart of the broker: sessions, subscriptions, and which message goes where.

use super::access::{Account, Audit, ConnectedClient, Guard};
use super::cluster::Mesh;
use super::store::{Change, Image, Item, ItemInfo, Msg, Saved, Store};
use super::serve::INSIDE;
use super::Settings;
use crate::client::lock;
use crate::packet::{AckKind, Filter, Publish, QoS, Reason, RetainHandling, Will};
use crate::topic::{split_share, Tree};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::{oneshot, watch, Notify};

/// A session that never ends by itself.
pub(crate) const FOREVER: u32 = u32::MAX;

pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn read<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|e| e.into_inner())
}

fn write<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|e| e.into_inner())
}

fn expired(msg: &Msg) -> bool {
    msg.expires.is_some_and(|at| at <= now())
}

fn size(msg: &Msg) -> usize {
    let more: usize = msg.properties.user.iter().map(|(k, v)| k.len() + v.len()).sum();
    msg.payload.len() + msg.topic.len() + more + 100
}

/// The open connection of a session.
struct Link {
    number: u64,
    kick: Option<oneshot::Sender<Reason>>,
    client: ConnectedClient,
}

pub(crate) struct Flight {
    pub id: u16,
    pub item: Item,
    pub received: bool,
}

#[derive(Default)]
struct Inner {
    link: Option<Link>,
    account: Option<Arc<Account>>,
    expiry: u32,
    away: Option<u64>,
    /// Since when this connection, or this absence, lasts.
    since: u64,
    queue: VecDeque<Item>,
    bytes: usize,
    flights: VecDeque<Flight>,
    took: BTreeSet<u16>,
    last_id: u16,
    subscriptions: HashMap<String, (Filter, Option<u32>)>,
    will: Option<Will>,
    /// When the last will is sent, if the client does not come back before.
    will_due: Option<u64>,
    gone: bool,
}

/// What the broker knows of a client, connected or not.
pub(crate) struct Session {
    pub id: String,
    pub user: String,
    inner: Mutex<Inner>,
    /// Something waits to be sent, or a place for it became free.
    pub wake: Notify,
}

impl Session {
    fn new(id: &str, user: &str) -> Self {
        Self { id: id.into(), user: user.into(), inner: Mutex::default(), wake: Notify::new() }
    }

    fn client(&self) -> Option<ConnectedClient> {
        lock(&self.inner).link.as_ref().map(|l| l.client.clone())
    }

    /// Whether a message should be queued here, and whether it should be saved.
    fn wants(&self, qos: QoS, kept: bool, settings: &Settings) -> Option<bool> {
        let inner = lock(&self.inner);
        if inner.gone || (inner.link.is_none() && qos == QoS::AtMostOnce) {
            return None;
        }
        if (inner.queue.len() >= settings.max_queued && !kept) || inner.bytes >= settings.max_queued_bytes {
            return None;
        }
        Some(qos != QoS::AtMostOnce && inner.expiry > 0)
    }

    fn push(&self, item: Item) {
        let mut inner = lock(&self.inner);
        inner.bytes += size(&item.msg);
        inner.queue.push_back(item);
        drop(inner);
        self.wake.notify_one();
    }

    fn save(&self, inner: &Inner) -> Saved {
        Saved {
            user: self.user.clone(),
            expiry: inner.expiry,
            away: inner.away,
            subscriptions: inner.subscriptions.values().cloned().collect(),
            took: inner.took.clone(),
            items: BTreeMap::new(),
        }
    }

    /// Messages that wait, with those on their way.
    fn all_items(inner: &mut Inner) -> Vec<(ItemInfo, Arc<Msg>)> {
        let info = |item: &Item, sent: Option<u16>, received: bool| {
            (ItemInfo { key: item.key, qos: item.qos, retain: item.retain, ids: item.ids.clone(), sent, received }, item.msg.clone())
        };
        let mut all: Vec<_> = inner.flights.drain(..).map(|f| info(&f.item, Some(f.id), f.received)).collect();
        all.extend(inner.queue.drain(..).filter(|i| i.qos != QoS::AtMostOnce).map(|i| info(&i, None, false)));
        inner.bytes = 0;
        all
    }

    fn fill(inner: &mut Inner, items: Vec<(ItemInfo, Arc<Msg>)>) {
        for (info, msg) in items {
            let item = Item { msg, qos: info.qos, retain: info.retain, ids: info.ids, key: info.key };
            match info.sent {
                Some(id) => inner.flights.push_back(Flight { id, item, received: info.received }),
                None => {
                    inner.bytes += size(&item.msg);
                    inner.queue.push_back(item);
                }
            }
        }
    }
}

struct Sub {
    session: Arc<Session>,
    filter: Filter,
    id: Option<u32>,
}

#[derive(Default)]
struct Group {
    name: String,
    members: Vec<Sub>,
    /// Other brokers of the cluster with members.
    nodes: Vec<String>,
    next: AtomicUsize,
}

/// The subscriptions to one filter.
#[derive(Default)]
struct Spot {
    direct: HashMap<String, Sub>,
    groups: Vec<Group>,
    nodes: HashSet<String>,
}

impl Spot {
    fn is_empty(&self) -> bool {
        self.direct.is_empty() && self.groups.is_empty() && self.nodes.is_empty()
    }
}

/// A group and its filter.
pub(crate) type Shared = (String, String);

#[derive(Default)]
struct Routes {
    tree: Tree<Spot>,
    /// How many clients of this broker use a group and filter.
    local: HashMap<(Option<String>, String), usize>,
    count: usize,
}

impl Routes {
    fn spot(&mut self, filter: &str, change: impl FnOnce(&mut Spot)) {
        let spot = self.tree.entry(filter).get_or_insert_default();
        change(spot);
        if spot.is_empty() {
            self.tree.remove(filter);
        }
    }
}

#[derive(Default)]
struct Kept {
    tree: Tree<Arc<Msg>>,
    count: usize,
    bytes: usize,
    /// Topics that were cleared, and when, so that another broker of the
    /// cluster does not bring them back.
    cleared: HashMap<String, u64>,
}

/// Where a message came from.
#[derive(Clone, Copy)]
pub(crate) enum Origin<'a> {
    Client(&'a str),
    /// Another broker of the cluster, which chose these groups of ours.
    Node(&'a [Shared]),
}

#[derive(Default)]
pub(crate) struct Counters {
    pub received: AtomicU64,
    pub sent: AtomicU64,
    pub dropped: AtomicU64,
    pub clients: AtomicUsize,
}

/// The messages that wait in a session.
pub(crate) type Items = Vec<(ItemInfo, Arc<Msg>)>;

pub(crate) struct Hub {
    pub settings: Settings,
    pub store: Option<Store>,
    pub guard: Mutex<Guard>,
    pub counters: Counters,
    pub cluster: OnceLock<Arc<Mesh>>,
    pub stop: watch::Sender<bool>,
    routes: RwLock<Routes>,
    kept: RwLock<Kept>,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    links: AtomicU64,
}

/// A connection that was let in.
pub(crate) struct Attached {
    pub session: Arc<Session>,
    pub present: bool,
    pub number: u64,
    pub kicked: oneshot::Receiver<Reason>,
}

/// What a client asks for when it connects.
pub(crate) struct Joining<'a> {
    pub client: ConnectedClient,
    pub account: Arc<Account>,
    pub clean: bool,
    pub expiry: u32,
    pub will: Option<&'a Will>,
}

/// How a connection ended.
pub(crate) struct Leaving {
    /// It said goodbye, so the last will is not sent.
    pub politely: bool,
    /// The client changed how long its session is kept.
    pub expiry: Option<u32>,
}

impl Hub {
    pub(crate) fn new(settings: Settings, store: Option<(Store, Image)>, guard: Guard) -> Arc<Self> {
        let (store, image) = store.map_or((None, Image::default()), |(s, i)| (Some(s), i));
        let hub = Arc::new(Self {
            settings,
            store,
            guard: Mutex::new(guard),
            counters: Counters::default(),
            cluster: OnceLock::new(),
            stop: watch::Sender::new(false),
            routes: RwLock::default(),
            kept: RwLock::default(),
            sessions: Mutex::default(),
            links: AtomicU64::new(0),
        });
        for msg in image.retained.into_values() {
            let _ = hub.keep(&msg, false);
        }
        for (id, mut saved) in image.sessions {
            let items = std::mem::take(&mut saved.items).into_values().collect();
            hub.restore(&id, saved, items);
        }
        hub
    }

    pub(crate) fn audit(&self, event: Audit) {
        match &event {
            Audit::Connected(c) => tracing::info!(target: "chyabrung::mqtt", client = c.client_id, user = c.user, ip = %c.ip, "connected"),
            Audit::Disconnected { client: c, reason } => {
                tracing::info!(target: "chyabrung::mqtt", client = c.client_id, user = c.user, "disconnected: {reason}")
            }
            Audit::Refused { client_id, user, ip, reason } => {
                tracing::warn!(target: "chyabrung::mqtt", client = client_id, user, %ip, "refused: {reason}")
            }
            Audit::LockedOut { ip } => tracing::warn!(target: "chyabrung::mqtt", %ip, "locked out after too many wrong logins"),
            Audit::Denied { client: c, action, topic } => {
                tracing::warn!(target: "chyabrung::mqtt", client = c.client_id, user = c.user, topic, "may not {action:?}")
            }
            Audit::Subscribed { client: c, filter } => tracing::debug!(target: "chyabrung::mqtt", client = c.client_id, filter, "subscribed"),
            Audit::Unsubscribed { client: c, filter } => {
                tracing::debug!(target: "chyabrung::mqtt", client = c.client_id, filter, "unsubscribed")
            }
        }
        for hear in &self.settings.audit {
            hear(&event);
        }
    }

    fn save(&self, change: impl FnOnce() -> Change) {
        if let Some(store) = &self.store {
            store.save(change());
        }
    }

    // ---- sessions ------------------------------------------------------

    /// Put a session of the store, or of another broker, into this one.
    pub(crate) fn restore(&self, id: &str, saved: Saved, items: Vec<(ItemInfo, Arc<Msg>)>) {
        let session = Arc::new(Session::new(id, &saved.user));
        let mut inner = lock(&session.inner);
        inner.expiry = saved.expiry;
        inner.away = Some(saved.away.unwrap_or_else(now));
        inner.since = inner.away.unwrap_or_default();
        inner.took = saved.took;
        inner.subscriptions = saved.subscriptions.into_iter().map(|(f, i)| (f.path.clone(), (f, i))).collect();
        Session::fill(&mut inner, items);
        let filters: Vec<_> = inner.subscriptions.values().cloned().collect();
        drop(inner);
        lock(&self.sessions).insert(id.to_string(), session.clone());
        for (filter, number) in filters {
            self.route_add(&session, filter, number);
        }
    }

    /// Let a client in. Another connection with its client id is ended.
    pub(crate) fn attach(&self, joining: Joining<'_>) -> Result<Attached, Reason> {
        let Joining { client, account, clean, expiry, will } = joining;
        let mut wills = Vec::new();
        let mut sessions = lock(&self.sessions);
        let old = sessions.get(&client.client_id).cloned();
        if let Some(old) = &old {
            // Without this, anybody could push out a client and read its messages.
            if old.user != client.user {
                return Err(Reason::BAD_CLIENT_ID);
            }
        } else if sessions.len() >= self.settings.max_sessions {
            return Err(Reason::QUOTA_EXCEEDED);
        }
        let most = account.max_clients.into_iter().chain(self.settings.max_clients_per_account).min().filter(|_| client.user != INSIDE);
        if let Some(most) = most {
            let of_account = |s: &&Arc<Session>| s.user == client.user && s.id != client.client_id && lock(&s.inner).link.is_some();
            if sessions.values().filter(of_account).count() >= most {
                return Err(Reason::QUOTA_EXCEEDED);
            }
        }
        let present = old.is_some() && !clean;
        let session = match old {
            Some(old) => {
                let mut inner = lock(&old.inner);
                let was_connected = inner.link.is_some();
                if let Some(kick) = inner.link.take().and_then(|l| l.kick) {
                    let _ = kick.send(Reason::TAKEN_OVER);
                }
                let wait = inner.will.as_ref().and_then(|w| w.properties.will_delay).unwrap_or(0);
                let will = inner.will.take();
                let send = clean || (was_connected && wait == 0);
                wills.extend(will.filter(|_| send));
                inner.will_due = None;
                drop(inner);
                if clean {
                    sessions.remove(&client.client_id);
                    self.forget(&old);
                    Arc::new(Session::new(&client.client_id, &client.user))
                } else {
                    old
                }
            }
            None => Arc::new(Session::new(&client.client_id, &client.user)),
        };
        sessions.insert(client.client_id.clone(), session.clone());
        let number = self.links.fetch_add(1, Ordering::Relaxed) + 1;
        let (kick, kicked) = oneshot::channel();
        let mut inner = lock(&session.inner);
        inner.link = Some(Link { number, kick: Some(kick), client: client.clone() });
        inner.account = Some(account.clone());
        inner.expiry = expiry;
        inner.away = None;
        inner.since = now();
        inner.will = will.cloned();
        // The account may have lost rights since the session was made.
        let lost: Vec<String> = (inner.subscriptions.keys())
            .filter(|path| !account.allows(super::Action::Subscribe, split_share(path).map_or("", |(_, f)| f)))
            .cloned()
            .collect();
        let saved = session.save(&inner);
        drop(inner);
        drop(sessions);
        self.save(|| if expiry > 0 { Change::Session(client.client_id.clone(), saved) } else { Change::Gone(client.client_id.clone()) });
        for path in lost {
            self.unsubscribe(&session, &path);
        }
        for will in wills {
            self.send_will(&client.client_id, will);
        }
        Ok(Attached { session, present, number, kicked })
    }

    /// A connection ended.
    pub(crate) fn detach(&self, session: &Arc<Session>, number: u64, leaving: Leaving) {
        let mut sessions = lock(&self.sessions);
        let mut inner = lock(&session.inner);
        if inner.link.as_ref().is_none_or(|l| l.number != number) {
            return;
        }
        inner.link = None;
        if let Some(expiry) = leaving.expiry {
            inner.expiry = expiry;
        }
        inner.away = Some(now());
        inner.since = now();
        let mut queue = std::mem::take(&mut inner.queue);
        queue.retain(|i| i.qos != QoS::AtMostOnce);
        inner.bytes = queue.iter().map(|i| size(&i.msg)).sum();
        inner.queue = queue;
        let mut will = if leaving.politely { None } else { inner.will.take() };
        inner.will = None;
        if inner.expiry == 0 {
            drop(inner);
            sessions.remove(&session.id);
            self.forget(session);
        } else {
            let delay = will.as_ref().and_then(|w| w.properties.will_delay).unwrap_or(0);
            if delay > 0 {
                inner.will_due = Some(now() + u64::from(delay) * 1000);
                inner.will = will.take();
            }
            let saved = session.save(&inner);
            drop(inner);
            self.save(|| Change::Session(session.id.clone(), saved));
        }
        drop(sessions);
        if let Some(will) = will {
            self.send_will(&session.id, will);
        }
    }

    /// Take a session that left the list apart.
    fn forget(&self, session: &Arc<Session>) {
        let mut inner = lock(&session.inner);
        inner.gone = true;
        let filters: Vec<String> = inner.subscriptions.drain().map(|(path, _)| path).collect();
        drop(inner);
        for path in filters {
            self.route_remove(session, &path);
        }
        self.save(|| Change::Gone(session.id.clone()));
    }

    fn send_will(&self, client: &str, will: Will) {
        let mut properties = will.properties;
        properties.will_delay = None;
        let publish = Publish { dup: false, qos: will.qos, retain: will.retain, topic: will.topic, id: 0, properties, payload: will.payload };
        let _ = self.accept(message(publish), Origin::Client(client));
    }

    /// Give a session to another broker of the cluster: it is there now.
    pub(crate) fn hand_over(&self, id: &str, user: &str, clean: bool) -> Result<Option<(Saved, Items)>, Reason> {
        let mut sessions = lock(&self.sessions);
        let Some(session) = sessions.get(id).cloned() else { return Ok(None) };
        if session.user != user {
            return Err(Reason::BAD_CLIENT_ID);
        }
        sessions.remove(id);
        let mut inner = lock(&session.inner);
        if let Some(kick) = inner.link.take().and_then(|l| l.kick) {
            let _ = kick.send(Reason::TAKEN_OVER);
        }
        let waits = inner.will.as_ref().and_then(|w| w.properties.will_delay).unwrap_or(0) > 0;
        let will = inner.will.take().filter(|_| clean || !waits);
        let saved = session.save(&inner);
        let items = Session::all_items(&mut inner);
        let keep = !clean && inner.expiry > 0;
        drop(inner);
        self.forget(&session);
        drop(sessions);
        if let Some(will) = will {
            self.send_will(id, will);
        }
        Ok(keep.then_some((saved, items)))
    }

    /// Add what another broker had for a session that is here too.
    pub(crate) fn merge(&self, id: &str, saved: Saved, items: Vec<(ItemInfo, Arc<Msg>)>) {
        let here = lock(&self.sessions).get(id).cloned();
        match here {
            Some(session) if session.user == saved.user => {
                // Packet ids of the other broker mean nothing here.
                let fresh = items.into_iter().filter(|(i, _)| !i.received).map(|(i, m)| (ItemInfo { sent: None, ..i }, m));
                let items = self.renumber(id, fresh.collect());
                Session::fill(&mut lock(&session.inner), items);
                session.wake.notify_one();
            }
            Some(_) => {}
            None => self.take_in(id, saved, items),
        }
    }

    /// Give messages of another broker numbers of this store.
    pub(crate) fn renumber(&self, id: &str, items: Vec<(ItemInfo, Arc<Msg>)>) -> Vec<(ItemInfo, Arc<Msg>)> {
        let renumber = |(mut info, msg): (ItemInfo, Arc<Msg>)| {
            info.key = 0;
            if let Some(store) = &self.store {
                info.key = store.key();
                store.save(Change::Queue { to: vec![(id.to_string(), info.clone())], msg: msg.clone() });
            }
            (info, msg)
        };
        items.into_iter().map(renumber).collect()
    }

    /// Put in a session that another broker handed over.
    pub(crate) fn take_in(&self, id: &str, saved: Saved, items: Vec<(ItemInfo, Arc<Msg>)>) {
        self.save(|| Change::Session(id.to_string(), Saved { items: BTreeMap::new(), ..saved.clone() }));
        let items = self.renumber(id, items);
        self.restore(id, saved, items);
    }

    /// Every session and since when it is connected or away.
    pub(crate) fn sessions_since(&self) -> Vec<(String, u64)> {
        lock(&self.sessions).values().map(|s| (s.id.clone(), lock(&s.inner).since)).collect()
    }

    pub(crate) fn user_of(&self, id: &str) -> Option<String> {
        lock(&self.sessions).get(id).map(|s| s.user.clone())
    }

    pub(crate) fn kick(&self, id: &str, reason: Reason) -> bool {
        let session = lock(&self.sessions).get(id).cloned();
        let kick = session.and_then(|s| lock(&s.inner).link.as_mut().and_then(|l| l.kick.take()));
        kick.is_some_and(|k| k.send(reason).is_ok())
    }

    pub(crate) fn clients(&self) -> Vec<ConnectedClient> {
        lock(&self.sessions).values().filter(|s| s.user != INSIDE).filter_map(|s| s.client()).collect()
    }

    pub(crate) fn session_count(&self) -> usize {
        lock(&self.sessions).len()
    }

    // ---- subscriptions -------------------------------------------------

    fn route_add(&self, session: &Arc<Session>, filter: Filter, id: Option<u32>) {
        let Some((group, path)) = split_share(&filter.path).map(|(g, p)| (g.map(str::to_string), p.to_string())) else { return };
        let mut routes = write(&self.routes);
        let sub = Sub { session: session.clone(), filter, id };
        let mut new = false;
        routes.spot(&path, |spot| match &group {
            None => new = spot.direct.insert(session.id.clone(), sub).is_none(),
            Some(name) => {
                let at = spot.groups.iter().position(|g| g.name == *name).unwrap_or_else(|| {
                    spot.groups.push(Group { name: name.clone(), ..Default::default() });
                    spot.groups.len() - 1
                });
                let members = &mut spot.groups[at].members;
                match members.iter_mut().find(|m| m.session.id == session.id) {
                    Some(member) => *member = sub,
                    None => {
                        members.push(sub);
                        new = true;
                    }
                }
            }
        });
        if new {
            routes.count += 1;
            let count = routes.local.entry((group.clone(), path.clone())).or_default();
            *count += 1;
            if let (1, Some(cluster)) = (*count, self.cluster.get()) {
                cluster.route(true, group, path);
            }
        }
    }

    fn route_remove(&self, session: &Arc<Session>, path: &str) {
        let Some((group, path)) = split_share(path).map(|(g, p)| (g.map(str::to_string), p.to_string())) else { return };
        let mut routes = write(&self.routes);
        let mut gone = false;
        // A newer session with the same client id may be there already.
        let same = |s: &Sub| Arc::ptr_eq(&s.session, session);
        routes.spot(&path, |spot| match &group {
            None => {
                if spot.direct.get(&session.id).is_some_and(same) {
                    spot.direct.remove(&session.id);
                    gone = true;
                }
            }
            Some(name) => {
                for g in spot.groups.iter_mut().filter(|g| g.name == *name) {
                    let before = g.members.len();
                    g.members.retain(|m| !same(m));
                    gone = g.members.len() < before;
                }
                spot.groups.retain(|g| !(g.members.is_empty() && g.nodes.is_empty()));
            }
        });
        if !gone {
            return;
        }
        routes.count -= 1;
        let key = (group, path);
        if let Some(count) = routes.local.get_mut(&key) {
            *count -= 1;
            if *count == 0 {
                routes.local.remove(&key);
                if let Some(cluster) = self.cluster.get() {
                    cluster.route(false, key.0, key.1);
                }
            }
        }
    }

    /// Subscribe a client. Retained messages are sent by [`Hub::send_kept`].
    /// Gives whether the subscription is new, or `None` when there are too many.
    pub(crate) fn subscribe(&self, session: &Arc<Session>, filter: Filter, id: Option<u32>) -> Option<bool> {
        let mut inner = lock(&session.inner);
        let new = !inner.subscriptions.contains_key(&filter.path);
        if new && inner.subscriptions.len() >= self.settings.max_subscriptions {
            return None;
        }
        inner.subscriptions.insert(filter.path.clone(), (filter.clone(), id));
        let saved = (inner.expiry > 0).then(|| session.save(&inner));
        drop(inner);
        if let Some(saved) = saved {
            self.save(|| Change::Session(session.id.clone(), saved));
        }
        self.route_add(session, filter, id);
        Some(new)
    }

    pub(crate) fn unsubscribe(&self, session: &Arc<Session>, path: &str) -> bool {
        let mut inner = lock(&session.inner);
        let was = inner.subscriptions.remove(path).is_some();
        let saved = (was && inner.expiry > 0).then(|| session.save(&inner));
        drop(inner);
        if let Some(saved) = saved {
            self.save(|| Change::Session(session.id.clone(), saved));
        }
        if was {
            self.route_remove(session, path);
        }
        was
    }

    /// Send the retained messages for a subscription that was just made.
    pub(crate) fn send_kept(&self, session: &Arc<Session>, filter: &Filter, id: Option<u32>, new: bool) {
        let wanted = match filter.retain_handling {
            RetainHandling::Always => true,
            RetainHandling::IfNew => new,
            RetainHandling::Never => false,
        };
        if !wanted || filter.path.starts_with("$share/") {
            return;
        }
        let mut found = Vec::new();
        read(&self.kept).tree.covered(&filter.path, &mut |msg| found.push(msg.clone()));
        for msg in found.into_iter().filter(|m| !expired(m)) {
            self.give(vec![Target { session: session.clone(), qos: msg.qos.min(filter.qos), retain: true, ids: id.into_iter().collect() }], &msg, true);
        }
    }

    /// What the clients of this broker listen to.
    pub(crate) fn local_routes(&self, then: impl FnOnce(Vec<(Option<String>, String)>)) {
        // Under the lock, so that no change gets lost between.
        let routes = write(&self.routes);
        then(routes.local.keys().cloned().collect());
    }

    /// Another broker of the cluster listens to this, or does not any more.
    pub(crate) fn node_route(&self, node: &str, on: bool, group: Option<String>, filter: &str) {
        let mut routes = write(&self.routes);
        routes.spot(filter, |spot| match group {
            None => {
                let _ = if on { spot.nodes.insert(node.to_string()) } else { spot.nodes.remove(node) };
            }
            Some(name) => {
                let at = spot.groups.iter().position(|g| g.name == name).unwrap_or_else(|| {
                    spot.groups.push(Group { name, ..Default::default() });
                    spot.groups.len() - 1
                });
                let nodes = &mut spot.groups[at].nodes;
                nodes.retain(|n| n != node);
                if on {
                    nodes.push(node.to_string());
                }
                spot.groups.retain(|g| !(g.members.is_empty() && g.nodes.is_empty()));
            }
        });
    }

    // ---- messages ------------------------------------------------------

    /// Take a message: keep it, and give it to everybody who listens. Gives
    /// how many do.
    pub(crate) fn accept(&self, msg: Msg, origin: Origin<'_>) -> Result<usize, Reason> {
        let msg = Arc::new(msg);
        if msg.retain && !matches!(origin, Origin::Node(_)) {
            self.keep(&msg, true)?;
            if let Some(cluster) = self.cluster.get() {
                cluster.keep(&msg);
            }
        }
        Ok(self.route(&msg, origin))
    }

    /// Keep a retained message. An empty one clears its topic. An older one
    /// than the one that is there is left out.
    pub(crate) fn keep(&self, msg: &Arc<Msg>, save: bool) -> Result<(), Reason> {
        let mut kept = write(&self.kept);
        let old = kept.tree.get(&msg.topic).map(|m| (m.at, size(m)));
        if old.is_some_and(|(at, _)| at > msg.at) || kept.cleared.get(&msg.topic).is_some_and(|at| *at > msg.at) {
            return Ok(());
        }
        let was = old.map_or(0, |(_, size)| size);
        if msg.payload.is_empty() {
            kept.tree.remove(&msg.topic);
            if self.settings.cluster {
                kept.cleared.insert(msg.topic.clone(), msg.at);
            }
            if old.is_some() {
                kept.count -= 1;
                kept.bytes -= was;
            }
        } else {
            if (old.is_none() && kept.count >= self.settings.max_retained) || kept.bytes - was + size(msg) > self.settings.max_retained_bytes {
                return Err(Reason::QUOTA_EXCEEDED);
            }
            kept.cleared.remove(&msg.topic);
            *kept.tree.entry(&msg.topic) = Some(msg.clone());
            kept.count += usize::from(old.is_none());
            kept.bytes = kept.bytes - was + size(msg);
        }
        // Under the lock: the store gets them in the same order.
        if save {
            self.save(|| Change::Retain(msg.clone()));
        }
        Ok(())
    }

    pub(crate) fn kept(&self, filter: &str) -> Vec<Arc<Msg>> {
        let mut found = Vec::new();
        read(&self.kept).tree.covered(filter, &mut |msg| found.push(msg.clone()));
        found.retain(|m| !expired(m));
        found
    }

    /// Retained messages and the topics that were cleared, for another broker.
    pub(crate) fn all_kept(&self) -> Vec<Arc<Msg>> {
        let kept = read(&self.kept);
        let mut all = Vec::new();
        for filter in ["#", "$SYS/#"] {
            kept.tree.covered(filter, &mut |msg| all.push(msg.clone()));
        }
        all.extend(kept.cleared.iter().map(|(topic, at)| Arc::new(Msg { topic: topic.clone(), at: *at, retain: true, ..Default::default() })));
        all
    }

    pub(crate) fn counts(&self) -> (usize, usize) {
        (read(&self.kept).count, read(&self.routes).count)
    }

    fn route(&self, msg: &Arc<Msg>, origin: Origin<'_>) -> usize {
        let from = match origin {
            Origin::Client(id) => Some(id),
            Origin::Node(_) => None,
        };
        let mut targets: Vec<Target> = Vec::new();
        let mut places: HashMap<String, usize> = HashMap::new();
        let mut nodes: HashMap<String, Vec<Shared>> = HashMap::new();
        let target = |sub: &Sub| Target {
            session: sub.session.clone(),
            qos: msg.qos.min(sub.filter.qos),
            retain: msg.retain && sub.filter.retain_as_published,
            ids: sub.id.into_iter().collect(),
        };
        read(&self.routes).tree.covering(&msg.topic, &mut |spot| {
            for sub in spot.direct.values() {
                if sub.filter.no_local && from == Some(sub.session.id.as_str()) {
                    continue;
                }
                let new = target(sub);
                match places.entry(sub.session.id.clone()) {
                    std::collections::hash_map::Entry::Occupied(at) => {
                        // One message for all subscriptions of a client.
                        let old: &mut Target = &mut targets[*at.get()];
                        old.qos = old.qos.max(new.qos);
                        old.retain |= new.retain;
                        old.ids.extend(new.ids);
                    }
                    std::collections::hash_map::Entry::Vacant(at) => {
                        at.insert(targets.len());
                        targets.push(new);
                    }
                }
            }
            for group in &spot.groups {
                let chosen = |s: &Shared| s.0 == group.name && crate::topic::covers(&s.1, &msg.topic);
                match origin {
                    Origin::Node(shared) if !shared.iter().any(chosen) => {}
                    _ => match group.pick(matches!(origin, Origin::Node(_))) {
                        Some(Picked::Here(sub)) => targets.push(target(sub)),
                        Some(Picked::Node(node)) => {
                            nodes.entry(node.to_string()).or_default().push((group.name.clone(), msg.topic.clone()));
                        }
                        None => {}
                    },
                }
            }
            if from.is_some() {
                for node in &spot.nodes {
                    nodes.entry(node.clone()).or_default();
                }
            }
        });
        let mut heard = targets.len();
        if !targets.is_empty() {
            self.give(targets, msg, false);
        }
        if let Some(cluster) = self.cluster.get() {
            heard += nodes.len();
            for (node, shared) in nodes {
                cluster.publish(&node, msg, shared);
            }
        }
        heard
    }

    fn give(&self, targets: Vec<Target>, msg: &Arc<Msg>, kept: bool) {
        let mut ready = Vec::with_capacity(targets.len());
        let mut saved = Vec::new();
        for Target { session, qos, retain, ids } in targets {
            let Some(save) = session.wants(qos, kept, &self.settings) else {
                if qos != QoS::AtMostOnce {
                    self.counters.dropped.fetch_add(1, Ordering::Relaxed);
                }
                continue;
            };
            let mut key = 0;
            if let Some(store) = self.store.as_ref().filter(|_| save) {
                key = store.key();
                saved.push((session.id.clone(), ItemInfo { key, qos, retain, ids: ids.clone(), sent: None, received: false }));
            }
            ready.push((session, Item { msg: msg.clone(), qos, retain, ids, key }));
        }
        // Saved first: a fast client could confirm it before.
        if !saved.is_empty() {
            self.save(|| Change::Queue { to: saved, msg: msg.clone() });
        }
        for (session, item) in ready {
            session.push(item);
        }
    }

    fn done(&self, session: &Session, item: &Item) {
        if item.key != 0 {
            self.save(|| Change::Done { session: session.id.clone(), key: item.key });
        }
    }

    /// What a client that came back did not confirm: to be sent again.
    pub(crate) fn resume<T>(&self, session: &Session, each: impl Fn(&Flight) -> T) -> Vec<T> {
        lock(&session.inner).flights.iter().map(each).collect()
    }

    /// The next message for a client, with its packet id. `most`: how many
    /// it takes before it confirms them.
    pub(crate) fn next(&self, session: &Session, most: usize) -> Option<(u16, Item)> {
        loop {
            let mut inner = lock(&session.inner);
            if inner.queue.front()?.qos != QoS::AtMostOnce && inner.flights.len() >= most {
                return None;
            }
            let item = inner.queue.pop_front()?;
            inner.bytes -= size(&item.msg);
            if expired(&item.msg) || inner.account.as_ref().is_some_and(|a| a.hides(&item.msg.topic)) {
                drop(inner);
                self.done(session, &item);
                continue;
            }
            if item.qos == QoS::AtMostOnce {
                return Some((0, item));
            }
            loop {
                inner.last_id = inner.last_id.checked_add(1).unwrap_or(1);
                if !inner.flights.iter().any(|f| f.id == inner.last_id) {
                    break;
                }
            }
            let id = inner.last_id;
            inner.flights.push_back(Flight { id, item: item.clone(), received: false });
            drop(inner);
            if item.key != 0 {
                self.save(|| Change::Sent { session: session.id.clone(), key: item.key, id, received: false });
            }
            return Some((id, item));
        }
    }

    /// A message can't be sent to this client at all.
    pub(crate) fn skip(&self, session: &Session, id: u16) {
        let flight = {
            let mut inner = lock(&session.inner);
            inner.flights.iter().position(|f| f.id == id).and_then(|at| inner.flights.remove(at))
        };
        if let Some(flight) = flight {
            self.done(session, &flight.item);
        }
    }

    /// The client confirmed a message. `true`: send `PUBREL`, and with which reason.
    pub(crate) fn confirmed(&self, session: &Session, kind: AckKind, id: u16, reason: Reason) -> Option<Reason> {
        let mut inner = lock(&session.inner);
        let Some(at) = inner.flights.iter().position(|f| f.id == id) else {
            return (kind == AckKind::Pubrec && !reason.is_error()).then_some(Reason::ID_NOT_FOUND);
        };
        let flight = &mut inner.flights[at];
        let two = flight.item.qos == QoS::ExactlyOnce;
        match kind {
            AckKind::Pubrec if two && !reason.is_error() => {
                flight.received = true;
                let key = flight.item.key;
                drop(inner);
                if key != 0 {
                    self.save(|| Change::Sent { session: session.id.clone(), key, id, received: true });
                }
                return Some(Reason::SUCCESS);
            }
            AckKind::Puback if !two => {}
            AckKind::Pubcomp if two && flight.received => {}
            AckKind::Pubrec if two => {}
            _ => return None,
        }
        let flight = inner.flights.remove(at);
        drop(inner);
        if let Some(flight) = flight {
            self.done(session, &flight.item);
        }
        session.wake.notify_one();
        None
    }

    /// Note the packet id of a message with QoS 2. `Some(true)`: it is new.
    /// `None`: there are too many.
    pub(crate) fn take(&self, session: &Session, id: u16, most: usize) -> Option<bool> {
        let mut inner = lock(&session.inner);
        if inner.took.contains(&id) {
            return Some(false);
        }
        if inner.took.len() >= most {
            return None;
        }
        inner.took.insert(id);
        let save = inner.expiry > 0;
        drop(inner);
        if save {
            self.save(|| Change::Took { session: session.id.clone(), id });
        }
        Some(true)
    }

    pub(crate) fn release(&self, session: &Session, id: u16) -> bool {
        let mut inner = lock(&session.inner);
        let was = inner.took.remove(&id);
        let save = was && inner.expiry > 0;
        drop(inner);
        if save {
            self.save(|| Change::Released { session: session.id.clone(), id });
        }
        was
    }

    /// Once a second: end old sessions and send last wills that are due.
    pub(crate) fn tidy(&self, often: bool) {
        let now = now();
        let mut wills = Vec::new();
        let mut sessions = lock(&self.sessions);
        let mut old = Vec::new();
        for (id, session) in sessions.iter() {
            let mut inner = lock(&session.inner);
            let Some(away) = inner.away.filter(|_| inner.link.is_none()) else { continue };
            let over = inner.expiry != FOREVER && now >= away + u64::from(inner.expiry) * 1000;
            if over || inner.will_due.is_some_and(|due| due <= now) {
                inner.will_due = None;
                wills.extend(inner.will.take().map(|w| (id.clone(), w)));
            }
            if over {
                old.push(id.clone());
            } else if !often {
                let (keep, late): (VecDeque<Item>, VecDeque<Item>) = inner.queue.drain(..).partition(|i| !expired(&i.msg));
                inner.bytes = keep.iter().map(|i| size(&i.msg)).sum();
                inner.queue = keep;
                late.iter().for_each(|i| self.done(session, i));
            }
        }
        let old: Vec<_> = old.iter().filter_map(|id| sessions.remove(id)).collect();
        old.iter().for_each(|s| self.forget(s));
        drop(sessions);
        for (id, will) in wills {
            self.send_will(&id, will);
        }
        if !often {
            lock(&self.guard).tidy();
            let mut kept = write(&self.kept);
            kept.cleared.retain(|_, at| *at + 3_600_000 > now);
            let mut late = Vec::new();
            kept.tree.covered("#", &mut |m| {
                if expired(m) {
                    late.push(m.clone());
                }
            });
            for msg in late {
                kept.tree.remove(&msg.topic);
                kept.count -= 1;
                kept.bytes -= size(&msg);
                self.save(|| Change::Retain(Arc::new(Msg { payload: Default::default(), ..(*msg).clone() })));
            }
        }
    }
}

struct Target {
    session: Arc<Session>,
    qos: QoS,
    retain: bool,
    ids: Vec<u32>,
}

enum Picked<'a> {
    Here(&'a Sub),
    Node(&'a str),
}

impl Group {
    /// One member after another. Members who are connected come first.
    fn pick(&self, only_here: bool) -> Option<Picked<'_>> {
        let (here, nodes) = (self.members.len(), if only_here { 0 } else { self.nodes.len() });
        let all = here + nodes;
        if all == 0 {
            return None;
        }
        let first = self.next.fetch_add(1, Ordering::Relaxed);
        let at = |n: usize| (first + n) % all;
        let ready = (0..all).map(at).find(|n| *n >= here || lock(&self.members[*n].session.inner).link.is_some());
        let chosen = ready.unwrap_or_else(|| at(0));
        Some(if chosen < here { Picked::Here(&self.members[chosen]) } else { Picked::Node(&self.nodes[chosen - here]) })
    }
}

/// A message as it arrived, for the broker.
pub(crate) fn message(publish: Publish) -> Msg {
    let at = now();
    let mut properties = publish.properties;
    properties.topic_alias = None;
    properties.subscription_ids.clear();
    let expires = properties.message_expiry.map(|s| at + u64::from(s) * 1000);
    Msg { topic: publish.topic, payload: publish.payload, qos: publish.qos, retain: publish.retain, properties, expires, at }
}

/// The packet for an item of a queue.
pub(crate) fn packet(item: &Item, id: u16, again: bool) -> Publish {
    let msg = &item.msg;
    let mut properties = msg.properties.clone();
    properties.subscription_ids = item.ids.clone();
    properties.message_expiry = msg.expires.map(|at| (at.saturating_sub(now()) / 1000).max(1) as u32);
    Publish { dup: again, qos: item.qos, retain: item.retain, topic: msg.topic.clone(), id, properties, payload: msg.payload.clone() }
}
