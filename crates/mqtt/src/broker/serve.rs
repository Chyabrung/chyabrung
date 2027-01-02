//! One client at the broker: from its first byte to its last.

use super::access::{refused, visitor_properties, Account, Action, Audit, ConnectedClient, Pace, Password, Visitor};
use super::hub::{message, packet, Attached, Hub, Joining, Leaving, Origin, FOREVER};
use crate::client::lock;
use crate::login::{ServerLogin, Step};
use crate::message::Message;
use crate::net::{Certificate, End, Reader, Wire};
use crate::packet::{encode, good_filter, AckKind, Connect, Filter, Packet, Properties, Publish, QoS, Reason, Version};
use bytes::BytesMut;
use chyabrung_core::Error;
use http::StatusCode;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::sync::mpsc;

/// Where a connection comes from.
pub(crate) struct Peer {
    pub ip: IpAddr,
    pub encrypted: bool,
    pub certificate: Option<Certificate>,
    /// A client inside this program, which needs no login.
    pub inside: bool,
}

impl Peer {
    pub(crate) fn inside() -> Self {
        Self { ip: IpAddr::V4(Ipv4Addr::LOCALHOST), encrypted: true, certificate: None, inside: true }
    }
}

/// The user of clients inside this program.
pub(crate) const INSIDE: &str = "$inside";

/// A packet on its way out. With a number, it waits until that change is saved.
type Out = (Packet, Option<u64>);

/// The largest packet of a client that did not log in yet.
const LARGEST_HELLO: usize = 256 * 1024;
/// The topic aliases a client may use.
const ALIASES: u16 = 32;
/// Write at most this much at once.
const FULL: usize = 64 * 1024;

struct Stop {
    reason: Reason,
    why: String,
    politely: bool,
    expiry: Option<u32>,
}

impl Stop {
    fn new(reason: Reason, why: impl Into<String>) -> Self {
        Self { reason, why: why.into(), politely: false, expiry: None }
    }

    fn lost(why: impl Into<String>) -> Self {
        Self::new(Reason::SUCCESS, why)
    }
}

impl From<End> for Stop {
    fn from(end: End) -> Self {
        match end {
            End::Refused(reason, why) => Self::new(reason, why),
            end => Self::lost(end.to_string()),
        }
    }
}

async fn flush(writer: &mut WriteHalf<Wire>, out: &mut BytesMut) -> std::io::Result<()> {
    while !out.is_empty() {
        writer.write_buf(out).await?;
    }
    writer.flush().await
}

/// Send a last packet and close.
async fn end(mut writer: WriteHalf<Wire>, mut reader: ReadHalf<Wire>, mut out: BytesMut, packet: Option<Packet>, version: Version) {
    if let Some(packet) = packet {
        encode(&packet, version, &mut out);
    }
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        let _ = flush(&mut writer, &mut out).await;
        let _ = writer.shutdown().await;
        // Closing with unread bytes would throw away what we just sent.
        let mut rest = [0u8; 1024];
        while matches!(reader.read(&mut rest).await, Ok(n) if n > 0) {}
    })
    .await;
}

pub(crate) async fn serve(hub: Arc<Hub>, wire: Wire, peer: Peer) {
    let (read, mut writer) = tokio::io::split(wire);
    let mut reader = Reader::new(read, Version::V5, LARGEST_HELLO);
    let time = hub.settings.login_timeout;
    let Ok(hello) = tokio::time::timeout(time, reader.next()).await else { return };
    let connect = match hello {
        Ok(Packet::Connect(connect)) => *connect,
        Err(End::Refused(Reason::UNSUPPORTED_VERSION, _)) => {
            let refuse = Packet::Connack { session_present: false, reason: Reason::UNSUPPORTED_VERSION, properties: Box::default() };
            return end(writer, reader.into_inner(), BytesMut::new(), Some(refuse), Version::V3).await;
        }
        _ => return,
    };
    let version = connect.version;
    reader.version = version;
    let (client_id, user) = (connect.client_id.clone(), connect.user.clone());
    let joined = tokio::time::timeout(time, join(&hub, connect, &peer, &mut reader, &mut writer)).await;
    let refuse = match joined {
        Ok(Ok(joined)) => return run(hub, joined, reader, writer).await,
        Ok(Err(refuse)) => refuse,
        Err(_) => Refuse::new(Reason::NOT_AUTHORIZED, "the login took too long"),
    };
    hub.audit(Audit::Refused { client_id, user, ip: peer.ip, reason: refuse.why });
    let properties = Box::new(Properties { server_reference: refuse.to, ..Default::default() });
    let packet = Packet::Connack { session_present: false, reason: refuse.reason, properties };
    end(writer, reader.into_inner(), BytesMut::new(), Some(packet), version).await;
}

struct Refuse {
    reason: Reason,
    why: String,
    /// Another server to use.
    to: Option<String>,
}

impl Refuse {
    fn new(reason: Reason, why: impl Into<String>) -> Self {
        Self { reason, why: why.into(), to: None }
    }
}

struct Joined {
    attached: Attached,
    client: ConnectedClient,
    account: Arc<Account>,
    version: Version,
    keep_alive: u16,
    /// Limits the client set.
    receive_maximum: usize,
    largest: usize,
    aliases: u16,
    expiry: u32,
    problems: bool,
    method: Option<String>,
    answers: Option<String>,
    connack: Packet,
}

async fn join(
    hub: &Arc<Hub>,
    connect: Connect,
    peer: &Peer,
    reader: &mut Reader<ReadHalf<Wire>>,
    writer: &mut WriteHalf<Wire>,
) -> Result<Joined, Refuse> {
    let settings = &hub.settings;
    let Connect { version, mut client_id, clean, keep_alive, will, user, password, properties } = connect;
    let five = version == Version::V5;
    let mut answer = Properties::default();
    if client_id.is_empty() {
        if !five && !clean {
            return Err(Refuse::new(Reason::BAD_CLIENT_ID, "a client without an id can't keep a session"));
        }
        client_id = format!("auto-{}", uuid::Uuid::new_v4().simple());
        answer.assigned_client_id = Some(client_id.clone());
    }
    if client_id.len() > 512 || client_id.chars().any(char::is_control) {
        return Err(Refuse::new(Reason::BAD_CLIENT_ID, "the client id is too long or has control characters"));
    }
    let visitor = Visitor {
        client_id: client_id.clone(),
        user,
        password: password.map(Password),
        ip: peer.ip,
        encrypted: peer.encrypted,
        certificate: peer.certificate.clone(),
        version,
        properties: visitor_properties(&properties),
    };
    let method = properties.authentication_method.clone();
    let account = if peer.inside {
        Account::new(INSIDE).full_access()
    } else {
        if lock(&hub.guard).is_locked_out(peer.ip) {
            return Err(Refuse::new(Reason::BANNED, "too many wrong logins"));
        }
        let checked = match &method {
            Some(name) => steps(hub, name, properties.authentication_data.clone(), &visitor, reader, writer, &mut answer).await,
            None => login(hub, &visitor).await,
        };
        match checked {
            Ok(account) => account,
            Err(e) => {
                let reason = match e.status() {
                    StatusCode::UNAUTHORIZED => Reason::BAD_LOGIN,
                    s if s.is_client_error() => Reason::NOT_AUTHORIZED,
                    _ => Reason::SERVER_UNAVAILABLE,
                };
                let reason = if e.code() == NO_METHOD { Reason::BAD_AUTHENTICATION_METHOD } else { reason };
                if reason == Reason::BAD_LOGIN && lock(&hub.guard).wrong(peer.ip) {
                    hub.audit(Audit::LockedOut { ip: peer.ip });
                }
                return Err(Refuse::new(reason, e.message()));
            }
        }
    };
    let wrong = |e: Error| Refuse::new(Reason::NOT_AUTHORIZED, e.message());
    let account = Arc::new(account.for_client(&client_id).map_err(wrong)?);
    if account.until.is_some_and(|t| t <= SystemTime::now()) {
        return Err(Refuse::new(Reason::NOT_AUTHORIZED, "the login expired"));
    }
    let client = ConnectedClient { client_id: client_id.clone(), user: account.name.clone(), ip: peer.ip, version };
    if let Some(will) = &will {
        if !permitted(hub, &client, &account, Action::Publish, &will.topic) {
            return Err(Refuse::new(Reason::NOT_AUTHORIZED, format!("it may not send its last will to `{}`", will.topic)));
        }
        if will.qos > settings.max_qos {
            return Err(Refuse::new(Reason::NO_SUCH_QOS, "the last will has a QoS that is not offered"));
        }
        if will.retain && !settings.retain {
            return Err(Refuse::new(Reason::NO_RETAIN, "retained messages are turned off"));
        }
    }
    if !peer.inside && hub.counters.clients.load(Ordering::Relaxed) >= settings.max_clients {
        return Err(Refuse::new(Reason::SERVER_BUSY, "too many clients are connected"));
    }
    let asked = match five {
        true => properties.session_expiry.unwrap_or(0),
        false if clean => 0,
        false => FOREVER,
    };
    let expiry = asked.min(settings.max_session);
    if let Some(cluster) = hub.cluster.get().filter(|_| !peer.inside) {
        if let Some(to) = cluster.better_server(hub.counters.clients.load(Ordering::Relaxed)).filter(|_| five) {
            return Err(Refuse { to: Some(to), ..Refuse::new(Reason::USE_ANOTHER_SERVER, "another broker has more room") });
        }
        cluster.fetch(hub, &client_id, &client.user, clean).await.map_err(|r| Refuse::new(r, "the client id belongs to another user"))?;
    }
    let joining = Joining { client: client.clone(), account: account.clone(), clean, expiry, will: will.as_ref() };
    let attached = hub.attach(joining).map_err(|reason| {
        let why = if reason == Reason::BAD_CLIENT_ID { "the client id belongs to another user" } else { "too many clients or sessions" };
        Refuse::new(reason, why)
    })?;
    hub.counters.clients.fetch_add(1, Ordering::Relaxed);
    let longest = settings.max_keep_alive;
    let keep_alive = if five && (keep_alive == 0 || keep_alive > longest) { longest } else { keep_alive };
    let plain = !client_id.contains(['/', '+', '#', '$']);
    let answers = (five && plain).then(|| format!("{}/{client_id}", settings.answers));
    if five {
        answer.session_expiry = (expiry != asked).then_some(expiry);
        answer.server_keep_alive = Some(keep_alive);
        answer.receive_maximum = Some(settings.receive_maximum);
        answer.maximum_packet_size = Some(settings.max_packet_size as u32);
        answer.topic_alias_maximum = Some(ALIASES);
        answer.maximum_qos = (settings.max_qos < QoS::ExactlyOnce).then_some(settings.max_qos as u8);
        answer.retain_available = (!settings.retain).then_some(0);
        answer.wildcards_available = (!settings.wildcards).then_some(0);
        answer.shared_available = (!settings.shared).then_some(0);
        answer.response_information = answers.clone().filter(|_| properties.request_response_information == Some(1));
        answer.authentication_method = method.clone();
    }
    let connack = Packet::Connack { session_present: attached.present, reason: Reason::SUCCESS, properties: Box::new(answer) };
    Ok(Joined {
        attached,
        client,
        account,
        version,
        keep_alive,
        receive_maximum: usize::from(properties.receive_maximum.unwrap_or(65_535)).min(settings.max_inflight),
        largest: properties.maximum_packet_size.unwrap_or(u32::MAX) as usize,
        aliases: properties.topic_alias_maximum.unwrap_or(0).min(ALIASES),
        expiry,
        problems: properties.request_problem_information != Some(0),
        method,
        answers,
        connack,
    })
}

/// Ask the logins of the broker one after another.
async fn login(hub: &Hub, visitor: &Visitor) -> Result<Account, Error> {
    let mut last = None;
    for login in &hub.settings.logins {
        match login.login(visitor).await {
            Ok(account) => return Ok(account),
            // A login server that is down is worth more to know than a wrong password.
            Err(e) if e.status().is_server_error() || last.is_none() => last = Some(e),
            Err(_) => {}
        }
    }
    if let (Some(account), None, None) = (&hub.settings.anonymous, &visitor.user, &visitor.password) {
        return Ok(account.clone());
    }
    Err(last.unwrap_or_else(refused))
}

const NO_METHOD: &str = "mqtt_login_method";

async fn steps(
    hub: &Hub,
    name: &str,
    data: Option<Vec<u8>>,
    visitor: &Visitor,
    reader: &mut Reader<ReadHalf<Wire>>,
    writer: &mut WriteHalf<Wire>,
    answer: &mut Properties,
) -> Result<Account, Error> {
    let Some((method, account)) = hub.settings.methods.iter().find(|(m, _)| m.name() == name) else {
        return Err(Error::forbidden(format!("the login method `{name}` is not offered")).with_code(NO_METHOD));
    };
    let mut login = method.start();
    let mut data = data.unwrap_or_default();
    loop {
        match login.step(data).await? {
            Step::Done { user, data } => {
                answer.authentication_data = data;
                return account(&user, visitor);
            }
            Step::Continue(challenge) => {
                let properties =
                    Properties { authentication_method: Some(name.into()), authentication_data: Some(challenge), ..Default::default() };
                let mut out = BytesMut::new();
                encode(&Packet::Auth { reason: Reason::CONTINUE_AUTHENTICATION, properties }, Version::V5, &mut out);
                flush(writer, &mut out).await.map_err(Error::from_err)?;
                data = match reader.next().await {
                    Ok(Packet::Auth { reason: Reason::CONTINUE_AUTHENTICATION, properties })
                        if properties.authentication_method.as_deref() == Some(name) =>
                    {
                        properties.authentication_data.unwrap_or_default()
                    }
                    _ => return Err(Error::bad_request("the client left the login")),
                };
            }
        }
    }
}

fn permitted(hub: &Hub, client: &ConnectedClient, account: &Account, action: Action, topic: &str) -> bool {
    let allowed = account.allows(action, topic) && hub.settings.rules.iter().all(|rule| rule(client, action, topic));
    if !allowed {
        hub.audit(Audit::Denied { client: client.clone(), action, topic: topic.into() });
    }
    allowed
}

/// Counts a client for as long as it is there.
struct Counted(Arc<Hub>);

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.counters.clients.fetch_sub(1, Ordering::Relaxed);
    }
}

async fn run(hub: Arc<Hub>, mut joined: Joined, mut reader: Reader<ReadHalf<Wire>>, mut writer: WriteHalf<Wire>) {
    let _counted = Counted(hub.clone());
    let version = joined.version;
    reader.largest = hub.settings.max_packet_size;
    hub.audit(Audit::Connected(joined.client.clone()));
    let (session, number) = (joined.attached.session.clone(), joined.attached.number);
    let mut kicked = std::mem::replace(&mut joined.attached.kicked, tokio::sync::oneshot::channel().1);
    let (say, hear) = mpsc::channel::<Out>(64);
    let mut out = BytesMut::new();
    encode(&joined.connack, version, &mut out);
    let mut stopping = hub.stop.subscribe();
    let until = joined.account.until.and_then(|t| t.duration_since(SystemTime::now()).ok());
    let stop = {
        let writing = write(&hub, &joined, &mut writer, &mut out, hear);
        let reading = read(&hub, &joined, &mut reader, say);
        tokio::select! {
            stop = reading => stop,
            stop = writing => stop,
            reason = &mut kicked => Stop::new(reason.unwrap_or(Reason::ADMINISTRATIVE), "another connection took over, or it was ended"),
            _ = stopping.wait_for(|stop| *stop) => Stop::new(Reason::SHUTTING_DOWN, "the broker stops"),
            () = async { match until { Some(time) => tokio::time::sleep(time).await, None => std::future::pending().await } } => {
                Stop::new(Reason::NOT_AUTHORIZED, "the login expired")
            }
        }
    };
    hub.detach(&session, number, Leaving { politely: stop.politely, expiry: stop.expiry });
    hub.audit(Audit::Disconnected { client: joined.client.clone(), reason: stop.why });
    let bye = (version == Version::V5 && stop.reason != Reason::SUCCESS).then(|| Packet::disconnect(stop.reason));
    end(writer, reader.into_inner(), out, bye, version).await;
}

async fn write(hub: &Hub, joined: &Joined, writer: &mut WriteHalf<Wire>, out: &mut BytesMut, mut hear: mpsc::Receiver<Out>) -> Stop {
    let session = &joined.attached.session;
    let version = joined.version;
    let mut aliases: HashMap<String, u16> = HashMap::new();
    let mut put = |hub: &Hub, mut publish: Publish, out: &mut BytesMut| {
        let before = out.len();
        if joined.aliases > 0 {
            match aliases.get(&publish.topic) {
                Some(alias) => {
                    publish.properties.topic_alias = Some(*alias);
                    publish.topic.clear();
                }
                None if aliases.len() < usize::from(joined.aliases) => {
                    let alias = aliases.len() as u16 + 1;
                    aliases.insert(publish.topic.clone(), alias);
                    publish.properties.topic_alias = Some(alias);
                }
                None => {}
            }
        }
        let (id, new) = (publish.id, (!publish.topic.is_empty()).then(|| publish.topic.clone()));
        encode(&Packet::Publish(publish), version, out);
        if out.len() - before > joined.largest {
            // The client does not take it, so for this client it is done.
            out.truncate(before);
            if let Some(alias) = new.filter(|_| joined.aliases > 0) {
                aliases.remove(&alias);
            }
            hub.counters.dropped.fetch_add(1, Ordering::Relaxed);
            hub.skip(session, id);
        } else {
            hub.counters.sent.fetch_add(1, Ordering::Relaxed);
        }
    };
    for again in hub.resume(session, |f| match f.received {
        true => Packet::ack(AckKind::Pubrel, f.id, Reason::SUCCESS),
        false => Packet::Publish(packet(&f.item, f.id, true)),
    }) {
        match again {
            Packet::Publish(publish) => put(hub, publish, out),
            other => encode(&other, version, out),
        }
    }
    let mut closed = false;
    loop {
        while let Ok((packet, number)) = hear.try_recv() {
            if let (Some(store), Some(number)) = (&hub.store, number) {
                store.safe(number).await;
            }
            encode(&packet, version, out);
        }
        while out.len() < FULL {
            let Some((id, item)) = hub.next(session, joined.receive_maximum) else { break };
            put(hub, packet(&item, id, false), out);
        }
        if !out.is_empty() {
            // A client that does not read must not hold on to its messages for ever.
            match tokio::time::timeout(Duration::from_secs(30), flush(writer, out)).await {
                Ok(Ok(())) => continue,
                Ok(Err(e)) => return Stop::lost(format!("the connection broke: {e}")),
                Err(_) => return Stop::lost("the client does not read what it gets"),
            }
        }
        tokio::select! {
            () = session.wake.notified() => {}
            next = hear.recv(), if !closed => match next {
                Some((packet, number)) => {
                    if let (Some(store), Some(number)) = (&hub.store, number) {
                        store.safe(number).await;
                    }
                    encode(&packet, version, out);
                }
                None => closed = true,
            }
        }
    }
}

struct Incoming<'a> {
    hub: &'a Arc<Hub>,
    joined: &'a Joined,
    say: mpsc::Sender<Out>,
    aliases: HashMap<u16, String>,
    pace: Option<Pace>,
    again: Option<Box<dyn ServerLogin>>,
}

async fn read(hub: &Arc<Hub>, joined: &Joined, reader: &mut Reader<ReadHalf<Wire>>, say: mpsc::Sender<Out>) -> Stop {
    let rate = joined.account.rate.into_iter().chain(hub.settings.rate).min();
    let mut incoming = Incoming { hub, joined, say, aliases: HashMap::new(), pace: rate.map(Pace::new), again: None };
    let patience = Duration::from_secs(u64::from(joined.keep_alive)) * 3 / 2;
    loop {
        let next = match patience.is_zero() {
            true => reader.next().await,
            false => match tokio::time::timeout(patience, reader.next()).await {
                Ok(next) => next,
                Err(_) => return Stop::new(Reason::KEEP_ALIVE_TIMEOUT, "nothing arrived for too long"),
            },
        };
        let packet = match next {
            Ok(packet) => packet,
            Err(end) => return end.into(),
        };
        if let Err(stop) = incoming.handle(packet).await {
            return stop;
        }
    }
}

impl Incoming<'_> {
    async fn say(&self, packet: Packet) {
        let _ = self.say.send((packet, None)).await;
    }

    fn explain(&self, why: &str) -> Properties {
        let tell = self.joined.version == Version::V5 && self.joined.problems;
        Properties { reason: tell.then(|| why.to_string()), ..Default::default() }
    }

    async fn handle(&mut self, packet: Packet) -> Result<(), Stop> {
        let session = &self.joined.attached.session;
        match packet {
            Packet::Publish(publish) => self.publish(publish).await?,
            Packet::Ack { kind: AckKind::Pubrel, id, .. } => {
                let known = self.hub.release(session, id);
                let number = self.hub.store.as_ref().filter(|_| known).map(|s| s.last());
                let reason = if known { Reason::SUCCESS } else { Reason::ID_NOT_FOUND };
                let _ = self.say.send((Packet::ack(AckKind::Pubcomp, id, reason), number)).await;
            }
            Packet::Ack { kind, id, reason, .. } => {
                if let Some(reason) = self.hub.confirmed(session, kind, id, reason) {
                    self.say(Packet::ack(AckKind::Pubrel, id, reason)).await;
                }
            }
            Packet::Subscribe { id, properties, filters } => self.subscribe(id, properties, filters).await?,
            Packet::Unsubscribe { id, filters, .. } => {
                let mut reasons = Vec::new();
                for filter in filters {
                    let was = self.hub.unsubscribe(session, &filter);
                    reasons.push(if was { Reason::SUCCESS } else { Reason::NO_SUBSCRIPTION });
                    if was {
                        self.hub.audit(Audit::Unsubscribed { client: self.joined.client.clone(), filter });
                    }
                }
                self.say(Packet::Unsuback { id, properties: Properties::default(), reasons }).await;
            }
            Packet::Pingreq => self.say(Packet::Pingresp).await,
            Packet::Disconnect { reason, properties } => {
                if self.joined.expiry == 0 && properties.session_expiry.is_some_and(|e| e > 0) {
                    return Err(Stop::new(Reason::PROTOCOL_ERROR, "a session can't be kept after all"));
                }
                let expiry = properties.session_expiry.map(|e| e.min(self.hub.settings.max_session));
                let politely = reason != Reason::DISCONNECT_WITH_WILL;
                return Err(Stop { politely, expiry, ..Stop::lost("it said goodbye") });
            }
            Packet::Auth { reason, properties } => self.login_again(reason, properties).await?,
            _ => return Err(Stop::new(Reason::PROTOCOL_ERROR, "a client can't send this packet")),
        }
        Ok(())
    }

    async fn publish(&mut self, mut publish: Publish) -> Result<(), Stop> {
        let (hub, joined) = (self.hub, self.joined);
        let (session, settings) = (&joined.attached.session, &hub.settings);
        if let Some(pace) = &mut self.pace {
            pace.wait().await;
        }
        hub.counters.received.fetch_add(1, Ordering::Relaxed);
        if !publish.properties.subscription_ids.is_empty() {
            return Err(Stop::new(Reason::PROTOCOL_ERROR, "a client can't send a subscription identifier"));
        }
        if let Some(alias) = publish.properties.topic_alias.take() {
            if alias == 0 || alias > ALIASES {
                return Err(Stop::new(Reason::BAD_TOPIC_ALIAS, "the topic alias is not valid"));
            }
            if publish.topic.is_empty() {
                let Some(topic) = self.aliases.get(&alias) else {
                    return Err(Stop::new(Reason::PROTOCOL_ERROR, "the topic alias is not known"));
                };
                publish.topic = topic.clone();
            } else {
                self.aliases.insert(alias, publish.topic.clone());
            }
        }
        if publish.qos > settings.max_qos {
            return Err(Stop::new(Reason::NO_SUCH_QOS, "this QoS is not offered"));
        }
        if publish.retain && !settings.retain {
            return Err(Stop::new(Reason::NO_RETAIN, "retained messages are turned off"));
        }
        let (id, qos) = (publish.id, publish.qos);
        let kind = if qos == QoS::ExactlyOnce { AckKind::Pubrec } else { AckKind::Puback };
        if qos == QoS::ExactlyOnce {
            match hub.take(session, id, usize::from(settings.receive_maximum)) {
                Some(true) => {}
                // It is here already: confirm it again, but don't send it on twice.
                Some(false) => {
                    self.confirm(Packet::ack(kind, id, Reason::SUCCESS)).await;
                    return Ok(());
                }
                None => return Err(Stop::new(Reason::RECEIVE_MAXIMUM_EXCEEDED, "too many unconfirmed messages")),
            }
        }
        let result = match permitted(hub, &joined.client, &joined.account, Action::Publish, &publish.topic) {
            false => Err(Reason::NOT_AUTHORIZED),
            true => match self.change(publish) {
                Some(publish) => hub.accept(message(publish), Origin::Client(&session.id)),
                None => Ok(0),
            },
        };
        if qos == QoS::AtMostOnce {
            return Ok(());
        }
        let five = joined.version == Version::V5;
        let answer = match result {
            Ok(0) if five => Packet::ack(kind, id, Reason::NO_MATCHING_SUBSCRIBERS),
            // Version 3 can't say that a message was refused.
            Err(reason) if five => {
                if qos == QoS::ExactlyOnce {
                    hub.release(session, id);
                }
                Packet::Ack { kind, id, reason, properties: self.explain(reason.text()) }
            }
            _ => Packet::ack(kind, id, Reason::SUCCESS),
        };
        self.confirm(answer).await;
        Ok(())
    }

    /// Confirm a message, as soon as it is safe on the disk.
    async fn confirm(&self, packet: Packet) {
        let _ = self.say.send((packet, self.hub.store.as_ref().map(|s| s.last()))).await;
    }

    /// Let the app look at a message before it goes on.
    fn change(&self, publish: Publish) -> Option<Publish> {
        let filters = &self.hub.settings.filters;
        if filters.is_empty() {
            return Some(publish);
        }
        let Publish { dup, qos, retain, topic, id, properties, payload } = publish;
        let mut message = Message { topic, data: payload, qos, retained: retain, again: dup, properties };
        for filter in filters {
            message = filter(&self.joined.client, message)?;
        }
        if !crate::topic::is_topic(&message.topic) {
            tracing::error!("a filter of the MQTT broker made the topic `{}`, which is not one", message.topic);
            return None;
        }
        let Message { topic, data, qos, retained, properties, .. } = message;
        Some(Publish { dup: false, qos, retain: retained, topic, id, properties, payload: data })
    }

    async fn subscribe(&mut self, id: u16, properties: Properties, filters: Vec<Filter>) -> Result<(), Stop> {
        let (hub, joined) = (self.hub, self.joined);
        let (session, settings) = (&joined.attached.session, &hub.settings);
        let number = properties.subscription_ids.first().copied();
        let mut reasons = Vec::new();
        let mut made = Vec::new();
        for mut filter in filters {
            let Some((group, path)) = good_filter(&filter.path) else {
                reasons.push(Reason::BAD_FILTER);
                continue;
            };
            if group.is_some() && filter.no_local {
                return Err(Stop::new(Reason::PROTOCOL_ERROR, "a shared subscription can't leave out own messages"));
            }
            let shared = group.is_some();
            let own = joined.answers.as_ref().is_some_and(|a| crate::topic::includes(&format!("{a}/#"), path));
            let reason = if shared && !settings.shared {
                Reason::NO_SHARED
            } else if !settings.wildcards && path.contains(['+', '#']) {
                Reason::NO_WILDCARDS
            } else if !own && !permitted(hub, &joined.client, &joined.account, Action::Subscribe, path) {
                Reason::NOT_AUTHORIZED
            } else {
                filter.qos = filter.qos.min(settings.max_qos);
                match hub.subscribe(session, filter.clone(), number) {
                    Some(new) => {
                        hub.audit(Audit::Subscribed { client: joined.client.clone(), filter: filter.path.clone() });
                        made.push((filter.clone(), new));
                        Reason(filter.qos as u8)
                    }
                    None => Reason::QUOTA_EXCEEDED,
                }
            };
            reasons.push(reason);
        }
        let number_saved = hub.store.as_ref().map(|s| s.last());
        let _ = self.say.send((Packet::Suback { id, properties: Properties::default(), reasons }, number_saved)).await;
        for (filter, new) in made {
            hub.send_kept(session, &filter, number, new);
        }
        Ok(())
    }

    async fn login_again(&mut self, reason: Reason, properties: Properties) -> Result<(), Stop> {
        let wrong = |why: &str| Stop::new(Reason::PROTOCOL_ERROR, why);
        let name = self.joined.method.clone().filter(|m| properties.authentication_method.as_ref() == Some(m));
        let Some(name) = name else { return Err(wrong("it logged in another way")) };
        let Some((method, _)) = self.hub.settings.methods.iter().find(|(m, _)| m.name() == name) else {
            return Err(wrong("it logged in another way"));
        };
        let mut login = match reason {
            Reason::REAUTHENTICATE => method.start(),
            _ => self.again.take().ok_or_else(|| wrong("no login was started"))?,
        };
        let step = login.step(properties.authentication_data.unwrap_or_default()).await;
        let (reason, data) = match step {
            Ok(Step::Continue(data)) => {
                self.again = Some(login);
                (Reason::CONTINUE_AUTHENTICATION, Some(data))
            }
            Ok(Step::Done { user, data }) if user == self.joined.client.user => (Reason::SUCCESS, data),
            Ok(_) => return Err(Stop::new(Reason::NOT_AUTHORIZED, "it logged in again as somebody else")),
            Err(e) => return Err(Stop::new(Reason::NOT_AUTHORIZED, format!("the second login failed: {}", e.message()))),
        };
        let properties = Properties { authentication_method: Some(name), authentication_data: data, ..Default::default() };
        self.say(Packet::Auth { reason, properties }).await;
        Ok(())
    }
}
