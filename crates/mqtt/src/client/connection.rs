//! Keeping the connection of a client: packets, confirmations and reconnecting.

use super::{seconds, Command, Listener, Options, Outgoing, Place, Sent, Server, State};
use crate::login::ClientLogin;
use crate::message::{Delivery, Done, Message};
use crate::net::{dial, End, Reader, Wire};
use crate::packet::{encode, AckKind, Connect, Filter, Packet, Properties, Publish, QoS, Reason, Version};
use crate::topic::covers;
use crate::url::Address;
use bytes::BytesMut;
use chyabrung_core::{Error, Result};
use futures_util::future::BoxFuture;
use http::StatusCode;
use rand::Rng;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

/// Messages with QoS 0 that may wait for a slow reader.
const MOST_WAITING: usize = 10_000;
/// Stop filling the write buffer at this size.
const FULL: usize = 256 * 1024;

/// A subscription that was left ends when nothing came for this long.
const QUIET: Duration = Duration::from_millis(300);

/// How long a client that is ended may still send what waits.
const GOODBYE: Duration = Duration::from_secs(5);

/// How long a program has after its start to subscribe to what the server kept.
const CLAIM: Duration = Duration::from_secs(30);

/// A step of a login, with the login to go on with.
type LoginStep = BoxFuture<'static, (Box<dyn ClientLogin>, Result<Vec<u8>>)>;

/// A message that the server did not confirm yet.
struct Flight {
    id: u16,
    out: Box<Outgoing>,
    /// QoS 2: it was received, and waits for the last step.
    received: bool,
}

struct Entry {
    filter: Filter,
    id: u32,
    listeners: Vec<Listener>,
    /// The packet that asked for it, or `None` when the server knows it.
    asked: Option<u16>,
    waiting: Vec<oneshot::Sender<Result<QoS>>>,
    /// Nobody wants more of it: the packet that says so, until it is confirmed.
    leaving: Option<u16>,
    /// The server confirmed that. What it had queued may still come: it ends
    /// at this time, later with each message.
    ends: Option<Instant>,
}

/// What lasts longer than a connection.
#[derive(Default)]
struct Session {
    queue: VecDeque<Box<Outgoing>>,
    flights: VecDeque<Flight>,
    used: HashSet<u16>,
    last_id: u16,
    /// Messages with QoS 2 that arrived and were not released yet.
    received: HashSet<u16>,
    entries: Vec<Entry>,
    last_entry: u32,
    client_id: String,
    unclaimed: VecDeque<Unclaimed>,
    claim_until: Option<Instant>,
}

/// A message the server kept while this program was away. It can come before
/// the program subscribed again, and waits for that.
struct Unclaimed {
    message: Message,
    done: Option<Arc<Done>>,
}

impl Session {
    fn packet_id(&mut self) -> Option<u16> {
        if self.used.len() >= 65_000 {
            return None;
        }
        loop {
            self.last_id = self.last_id.checked_add(1).unwrap_or(1);
            if self.used.insert(self.last_id) {
                return Some(self.last_id);
            }
        }
    }
}

enum Lost {
    /// The app ended it.
    Ended,
    Again(String),
    Refused(Reason, String),
    Moved(String),
}

struct Connection {
    reader: Reader<ReadHalf<Wire>>,
    writer: WriteHalf<Wire>,
    server: Arc<Server>,
    keep_alive: Duration,
    login: Option<Box<dyn ClientLogin>>,
}

/// Run a client until it ends.
pub(super) async fn drive(
    options: Options,
    mut commands: mpsc::UnboundedReceiver<Command>,
    state: watch::Sender<State>,
    mut stop: watch::Receiver<bool>,
    first_must_work: bool,
) {
    let mut session = Session {
        client_id: options.client_id.clone(),
        // A number of an earlier run must not fit to another subscription of this one.
        last_entry: rand::thread_rng().gen_range(0..268_435_455),
        claim_until: (!options.session.is_zero()).then(|| Instant::now() + CLAIM),
        ..Default::default()
    };
    let (tell, mut finished) = mpsc::unbounded_channel();
    let (mut clean, mut wait, mut number, mut hops) = (options.clean, options.backoff.0, 0u64, 0);
    let mut moved: Option<Address> = None;
    let mut server = 0;
    let mut first = first_must_work;
    let mut leaving: Option<Instant> = None;
    loop {
        number += 1;
        let place = match (&options.place, &moved) {
            (_, Some(address)) => Ok(address.clone()),
            (Ok(Place::Servers(all)), None) => Ok(all[server % all.len()].clone()),
            (Ok(Place::Inside(make)), None) => Err(make.clone()),
            (Err(_), None) => return,
        };
        let opening = tokio::time::timeout(options.timeout, open(&options, &place, clean, &session.client_id));
        let opened = tokio::select! {
            opened = opening => opened.unwrap_or_else(|_| Err(Lost::Again(format!("the server did not answer in {:?}", options.timeout)))),
            () = ending(&mut stop, &mut leaving, idle(&session, &commands)) => return,
        };
        let started = Instant::now();
        let lost = match opened {
            Ok((connection, assigned)) => {
                clean = false;
                first = false;
                if let Some(id) = assigned {
                    session.client_id = id;
                }
                tracing::debug!("connected to MQTT");
                state.send_replace(State::Ready(connection.server.clone()));
                let mut run = Run::new(&options, &mut session, connection, number, &tell);
                run.go(&mut commands, &mut finished, &mut stop, &mut leaving).await
            }
            Err(lost) => lost,
        };
        let why = match lost {
            Lost::Ended => return,
            Lost::Moved(to) => {
                let next = place.as_ref().ok().and_then(|from| from.redirected(&to)).filter(|_| hops < 5);
                hops += 1;
                match next {
                    Some(next) => {
                        tracing::info!("the MQTT server sends us to {next}");
                        moved = Some(next);
                        state.send_replace(State::Waiting(None));
                        continue;
                    }
                    None => "the MQTT server sends us to another one that can't be used".to_string(),
                }
            }
            Lost::Refused(reason, why) => {
                if first {
                    let status = match reason {
                        Reason::BAD_LOGIN | Reason::BAD_AUTHENTICATION_METHOD => StatusCode::UNAUTHORIZED,
                        Reason::NOT_AUTHORIZED | Reason::BANNED => StatusCode::FORBIDDEN,
                        _ => StatusCode::SERVICE_UNAVAILABLE,
                    };
                    state.send_replace(State::Refused(status, why));
                    return;
                }
                why
            }
            Lost::Again(why) => why,
        };
        if first {
            let servers = matches!(&options.place, Ok(Place::Servers(all)) if server + 1 < all.len());
            if !servers {
                state.send_replace(State::Refused(StatusCode::SERVICE_UNAVAILABLE, why));
                return;
            }
        } else {
            tracing::warn!("no connection to MQTT: {why}");
            state.send_replace(State::Waiting(Some(why)));
        }
        // Two clients with the same id would push each other out without an end.
        if started.elapsed() > options.backoff.1 {
            wait = options.backoff.0;
            hops = 0;
        }
        moved = None;
        server += 1;
        if first {
            continue;
        }
        let pause = wait.mul_f64(rand::thread_rng().gen_range(0.75..1.25));
        wait = (wait * 2).min(options.backoff.1);
        tokio::select! {
            () = tokio::time::sleep(pause) => {}
            () = ending(&mut stop, &mut leaving, idle(&session, &commands)) => return,
        }
    }
}

/// Whether nothing waits to be sent.
fn idle(session: &Session, commands: &mpsc::UnboundedReceiver<Command>) -> bool {
    session.queue.is_empty() && session.flights.is_empty() && commands.is_empty()
}

/// Resolves when a client that was ended had its time to send what waits.
async fn ending(stop: &mut watch::Receiver<bool>, leaving: &mut Option<Instant>, idle: bool) {
    let until = match *leaving {
        Some(until) => until,
        None => {
            // An error: the last client is gone.
            let _ = stop.wait_for(|stop| *stop).await;
            *leaving.insert(Instant::now() + GOODBYE)
        }
    };
    if idle {
        return;
    }
    tokio::time::sleep_until(until).await;
}

async fn say(writer: &mut WriteHalf<Wire>, packet: &Packet, version: Version) -> Result<(), Lost> {
    let mut out = BytesMut::new();
    encode(packet, version, &mut out);
    let broken = |e| Lost::Again(End::Broken(e).to_string());
    writer.write_all(&out).await.map_err(broken)?;
    writer.flush().await.map_err(broken)
}

fn explain(reason: Reason, properties: &Properties) -> String {
    let more = properties.reason.as_ref().map(|r| format!(" ({r})")).unwrap_or_default();
    format!("the MQTT server refused the connection: {}{more}", reason.text())
}

async fn open(
    options: &Options,
    place: &Result<Address, super::Inside>,
    clean: bool,
    client_id: &str,
) -> Result<(Connection, Option<String>), Lost> {
    let again = |e: Error| Lost::Again(e.message().to_string());
    let login = match &options.credentials {
        Some(login) => Some(login().await.map_err(again)?),
        None => None,
    };
    let wire = match place {
        Ok(address) => dial(address, &options.tls).await.map_err(again)?,
        Err(make) => make(),
    };
    let (read, mut writer) = tokio::io::split(wire);
    let version = options.version;
    let five = version == Version::V5;
    let mut steps = options.method.as_ref().filter(|_| five).map(|m| (m.name(), m.start()));
    let mut properties = Properties::default();
    if five {
        properties.session_expiry = (!options.session.is_zero()).then(|| seconds(options.session));
        properties.receive_maximum = Some(options.receive_maximum);
        properties.maximum_packet_size = Some(options.largest);
        properties.topic_alias_maximum = (options.aliases > 0).then_some(options.aliases);
        properties.request_response_information = Some(1);
        properties.user = options.properties.clone();
        if let Some((name, steps)) = &mut steps {
            properties.authentication_method = Some(name.clone());
            properties.authentication_data = Some(steps.first().map_err(again)?);
        }
    }
    let (user, password) = login.map(|(u, p)| (Some(u), Some(p.into_bytes().into()))).unwrap_or_default();
    let mut will = options.will.as_ref().and_then(|w| w.0.clone().ok());
    if let (Some(will), false) = (&mut will, five) {
        will.properties = Properties::default();
    }
    let keep_alive = seconds(options.keep_alive).min(65_535) as u16;
    let clean = clean || (!five && options.session.is_zero());
    let connect = Connect { version, client_id: client_id.to_string(), clean, keep_alive, will, user, password, properties };
    say(&mut writer, &Packet::Connect(Box::new(connect)), version).await?;
    let mut reader = Reader::new(read, version, options.largest as usize);
    let (session_present, properties) = loop {
        match reader.next().await.map_err(|e| Lost::Again(e.to_string()))? {
            Packet::Connack { reason, properties, .. } if reason != Reason::SUCCESS => {
                let moved = matches!(reason, Reason::USE_ANOTHER_SERVER | Reason::SERVER_MOVED);
                return Err(match properties.server_reference.clone().filter(|_| moved) {
                    Some(to) => Lost::Moved(to),
                    None => Lost::Refused(reason, explain(reason, &properties)),
                });
            }
            Packet::Connack { session_present, properties, .. } => break (session_present, *properties),
            Packet::Auth { reason: Reason::CONTINUE_AUTHENTICATION, properties } => {
                let Some((name, steps)) = &mut steps else { return Err(Lost::Again("the server asks for a login that was not started".into())) };
                let data = steps.next(properties.authentication_data.unwrap_or_default()).await;
                let data = data.map_err(|e| Lost::Refused(Reason::BAD_LOGIN, e.message().to_string()))?;
                let properties =
                    Properties { authentication_method: Some(name.clone()), authentication_data: Some(data), ..Default::default() };
                say(&mut writer, &Packet::Auth { reason: Reason::CONTINUE_AUTHENTICATION, properties }, version).await?;
            }
            _ => return Err(Lost::Again("the server did not answer like an MQTT server".into())),
        }
    };
    let login = match steps {
        Some((_, mut steps)) => {
            steps.finish(properties.authentication_data.clone()).map_err(|e| Lost::Refused(Reason::BAD_LOGIN, e.message().to_string()))?;
            Some(steps)
        }
        None => None,
    };
    let yes = |value: Option<u8>| value != Some(0);
    let assigned = properties.assigned_client_id.clone();
    let server = Server {
        version,
        session_present,
        client_id: assigned.clone().unwrap_or_else(|| client_id.to_string()),
        maximum_qos: properties.maximum_qos.and_then(QoS::read).unwrap_or(QoS::ExactlyOnce),
        retain: yes(properties.retain_available),
        wildcards: yes(properties.wildcards_available),
        shared_subscriptions: yes(properties.shared_available),
        subscription_ids: five && yes(properties.subscription_ids_available),
        receive_maximum: properties.receive_maximum.unwrap_or(65_535),
        max_packet_size: properties.maximum_packet_size.unwrap_or(u32::MAX),
        topic_aliases: properties.topic_alias_maximum.unwrap_or(0).min(options.aliases),
        response_information: properties.response_information,
    };
    let keep_alive = Duration::from_secs(u64::from(properties.server_keep_alive.unwrap_or(keep_alive)));
    Ok((Connection { reader, writer, server: Arc::new(server), keep_alive, login }, assigned))
}

/// One connection at work.
struct Run<'a> {
    options: &'a Options,
    session: &'a mut Session,
    connection: Connection,
    number: u64,
    tell: &'a mpsc::UnboundedSender<(u64, u16)>,
    out: BytesMut,
    flush: bool,
    version: Version,
    /// Topics the server sent a number for, and those we did.
    their_aliases: HashMap<u16, String>,
    our_aliases: HashMap<String, u16>,
    /// Messages to confirm, in the order they came, and whether they are handled.
    confirm: VecDeque<(u16, QoS, bool)>,
    again: Option<oneshot::Sender<Result<()>>>,
    step: Option<LoginStep>,
    sent: Instant,
    heard: Instant,
    asked: Option<Instant>,
}

impl<'a> Run<'a> {
    fn new(options: &'a Options, session: &'a mut Session, connection: Connection, number: u64, tell: &'a mpsc::UnboundedSender<(u64, u16)>) -> Self {
        let now = Instant::now();
        Self {
            options,
            session,
            connection,
            number,
            tell,
            version: options.version,
            out: BytesMut::new(),
            flush: false,
            their_aliases: HashMap::new(),
            our_aliases: HashMap::new(),
            confirm: VecDeque::new(),
            again: None,
            step: None,
            sent: now,
            heard: now,
            asked: None,
        }
    }

    fn put(&mut self, packet: &Packet) {
        encode(packet, self.version, &mut self.out);
        self.flush = true;
        self.sent = Instant::now();
    }

    /// Go on where the last connection stopped.
    fn resume(&mut self) {
        let present = self.connection.server.session_present;
        let flights: HashSet<u16> = self.session.flights.iter().map(|f| f.id).collect();
        self.session.used = flights;
        // The server sends these again; with QoS 2 it does not.
        self.session.unclaimed.retain(|u| !present || u.done.is_none() || u.message.qos == QoS::ExactlyOnce);
        if !present {
            self.session.received.clear();
            // The server knows nothing: start the unconfirmed messages again.
            while let Some(flight) = self.session.flights.pop_back() {
                self.session.used.remove(&flight.id);
                match flight.received {
                    true => finish(*flight.out, Ok(Sent { reason: Reason::SUCCESS })),
                    false => self.session.queue.push_front(flight.out),
                }
            }
        }
        let again: Vec<Packet> = (self.session.flights.iter())
            .map(|f| match f.received {
                true => Packet::ack(AckKind::Pubrel, f.id, Reason::SUCCESS),
                false => Packet::Publish(Publish { dup: true, id: f.id, ..f.out.publish.clone() }),
            })
            .collect();
        again.iter().for_each(|p| self.put(p));
        // A new session does not have what was left.
        self.session.entries.retain(|e| present || e.leaving.is_none());
        for at in 0..self.session.entries.len() {
            if self.session.entries[at].leaving.is_some() {
                self.leave(at);
                continue;
            }
            let asked = self.session.entries[at].asked.take();
            let open = !self.session.entries[at].waiting.is_empty();
            if !present {
                // Everybody learns anew what is the latest.
                self.session.entries[at].listeners.iter_mut().for_each(|l| l.settled = false);
            }
            if !present || asked.is_some() || open {
                self.ask_for(at);
            }
        }
    }

    fn leave(&mut self, at: usize) {
        let Some(id) = self.session.packet_id() else { return };
        let entry = &mut self.session.entries[at];
        entry.leaving = Some(id);
        let filters = vec![entry.filter.path.clone()];
        self.put(&Packet::Unsubscribe { id, properties: Properties::default(), filters });
    }

    fn ask_for(&mut self, at: usize) {
        let Some(id) = self.session.packet_id() else { return };
        let entry = &mut self.session.entries[at];
        entry.asked = Some(id);
        let properties = Properties {
            subscription_ids: if self.connection.server.subscription_ids { vec![entry.id] } else { vec![] },
            ..Default::default()
        };
        let packet = Packet::Subscribe { id, properties, filters: vec![entry.filter.clone()] };
        self.put(&packet);
    }

    async fn go(
        &mut self,
        commands: &mut mpsc::UnboundedReceiver<Command>,
        finished: &mut mpsc::UnboundedReceiver<(u64, u16)>,
        stop: &mut watch::Receiver<bool>,
        leaving: &mut Option<Instant>,
    ) -> Lost {
        self.resume();
        let every = self.connection.keep_alive.max(Duration::from_secs(1)) / 4;
        let mut tick = tokio::time::interval(every);
        let mut drained = false;
        let lost = loop {
            self.pump();
            // An old server knows no limit: wait with reading instead.
            let room = self.version == Version::V5 || self.confirm.len() < usize::from(self.options.receive_maximum);
            let busy = !self.out.is_empty() || self.flush;
            if leaving.is_some() && !busy && idle(self.session, commands) {
                let _ = say(&mut self.connection.writer, &Packet::disconnect(Reason::SUCCESS), self.version).await;
                let _ = self.connection.writer.shutdown().await;
                break Lost::Ended;
            }
            let full = self.session.queue.len() > 1000;
            let ends = self.session.entries.iter().filter_map(|e| e.ends).min();
            let until = leaving.unwrap_or_else(Instant::now);
            let (repeating, step) = (self.step.is_some(), &mut self.step);
            let Connection { reader, writer, .. } = &mut self.connection;
            let (out, flush) = (&mut self.out, &mut self.flush);
            let writing = async {
                while !out.is_empty() {
                    writer.write_buf(out).await?;
                }
                writer.flush().await?;
                *flush = false;
                Ok::<_, std::io::Error>(())
            };
            tokio::select! {
                wrote = writing, if busy => if let Err(e) = wrote {
                    // The server may have said why before it closed.
                    let last = tokio::time::timeout(Duration::from_millis(200), self.connection.reader.next()).await;
                    if let Ok(Ok(Packet::Disconnect { reason, properties })) = last {
                        break bye(reason, properties);
                    }
                    break Lost::Again(End::Broken(e).to_string());
                },
                packet = reader.next(), if room => match packet {
                    Ok(packet) => {
                        self.heard = Instant::now();
                        self.asked = None;
                        if let Err(lost) = self.receive(packet) {
                            break lost;
                        }
                    }
                    Err(End::Refused(reason, why)) => {
                        let _ = say(&mut self.connection.writer, &Packet::disconnect(reason), self.version).await;
                        break Lost::Again(format!("the server sent a packet that is not valid: {why}"));
                    }
                    Err(e) => break Lost::Again(e.to_string()),
                },
                command = commands.recv(), if !full && !drained => match command {
                    Some(command) => self.command(command),
                    // The last client is gone: send what waits, then leave.
                    None => drained = true,
                },
                Some((number, id)) = finished.recv() => if number == self.number {
                    self.handled(id);
                },
                () = tokio::time::sleep_until(ends.unwrap_or_else(Instant::now)), if ends.is_some() => {
                    self.session.entries.retain(|e| e.ends.is_none_or(|at| at > Instant::now()));
                },
                _ = tick.tick() => if let Some(lost) = self.keep_alive(room) {
                    break lost;
                },
                (login, data) = async { match step { Some(step) => step.await, None => std::future::pending().await } }, if repeating => {
                    self.step = None;
                    self.connection.login = Some(login);
                    match data {
                        Ok(data) => self.login_step(Reason::CONTINUE_AUTHENTICATION, data),
                        Err(e) => if let Some(again) = self.again.take() {
                            let _ = again.send(Err(e));
                        }
                    }
                },
                () = async { drop(stop.wait_for(|stop| *stop).await) }, if leaving.is_none() => *leaving = Some(Instant::now() + GOODBYE),
                () = tokio::time::sleep_until(until), if leaving.is_some() => break Lost::Ended,
            }
        };
        if let Some(again) = self.again.take() {
            let _ = again.send(Err(Error::unavailable("the MQTT connection was lost during the login")));
        }
        lost
    }

    fn keep_alive(&mut self, room: bool) -> Option<Lost> {
        if self.session.claim_until.is_some_and(|until| Instant::now() > until) {
            self.session.claim_until = None;
            for kept in self.session.unclaimed.drain(..).filter(|u| u.done.is_some()) {
                tracing::warn!("nothing in this program listens to `{}`: a message the server kept is dropped", kept.message.topic);
            }
        }
        let every = self.connection.keep_alive;
        if every.is_zero() {
            return None;
        }
        if let Some(asked) = self.asked {
            if room && asked.elapsed() > (every / 2).max(Duration::from_secs(5)) {
                return Some(Lost::Again("the server does not answer any more".into()));
            }
            return None;
        }
        if self.sent.elapsed().max(self.heard.elapsed()) >= every / 2 {
            self.put(&Packet::Pingreq);
            self.asked = Some(Instant::now());
        }
        None
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Publish(out) => self.session.queue.push_back(out),
            Command::Subscribe { mut filter, listener, done } => {
                if self.version == Version::V3 {
                    filter = Filter { path: filter.path, qos: filter.qos, ..Default::default() };
                }
                let server = &self.connection.server;
                let refused = if filter.path.starts_with("$share/") && !server.shared_subscriptions {
                    Some(Reason::NO_SHARED)
                } else if filter.path.contains(['+', '#']) && !server.wildcards {
                    Some(Reason::NO_WILDCARDS)
                } else {
                    None
                };
                if let Some(reason) = refused {
                    let _ = done.send(Err(Error::unavailable(format!("the MQTT server can't do `{}`: {}", filter.path, reason.text()))));
                    return;
                }
                let known = self.session.entries.iter().position(|e| e.filter.path == filter.path && e.leaving.is_none());
                if known.is_none() {
                    let path = crate::topic::split_share(&filter.path).map_or("", |(_, f)| f);
                    for kept in self.session.unclaimed.iter_mut().filter(|u| covers(path, &u.message.topic)) {
                        let _ = listener.to.send(Delivery { message: kept.message.clone(), done: kept.done.take() });
                    }
                }
                let at = match known {
                    Some(at) => {
                        let entry = &mut self.session.entries[at];
                        filter.qos = filter.qos.max(entry.filter.qos);
                        entry.filter = filter;
                        at
                    }
                    None => {
                        self.session.last_entry = self.session.last_entry % 268_435_455 + 1;
                        let id = self.session.last_entry;
                        let entry = Entry { filter, id, listeners: vec![], asked: None, waiting: vec![], leaving: None, ends: None };
                        self.session.entries.push(entry);
                        self.session.entries.len() - 1
                    }
                };
                let entry = &mut self.session.entries[at];
                entry.listeners.push(listener);
                entry.waiting.push(done);
                if entry.asked.is_none() {
                    self.ask_for(at);
                }
            }
            Command::Gone(path) => {
                let Some(at) = self.session.entries.iter().position(|e| e.filter.path == path && e.leaving.is_none()) else { return };
                self.session.entries[at].listeners.retain(|l| !l.to.is_closed());
                if self.session.entries[at].listeners.is_empty() {
                    let entry = self.session.entries.remove(at);
                    if let Some(id) = self.session.packet_id() {
                        self.put(&Packet::Unsubscribe { id, properties: Properties::default(), filters: vec![entry.filter.path] });
                    }
                }
            }
            Command::Leave(path, who) => {
                let mine = |l: &Listener| Arc::ptr_eq(&l.waiting, &who);
                let found = self.session.entries.iter().position(|e| e.filter.path == path && e.leaving.is_none() && e.listeners.iter().any(mine));
                let Some(at) = found else { return };
                match self.session.entries[at].listeners.len() {
                    1 => self.leave(at),
                    _ => self.session.entries[at].listeners.retain(|l| !mine(l)),
                }
            }
            Command::LoginAgain(done) => {
                let Some(method) = self.options.method.as_ref().filter(|_| self.version == Version::V5) else {
                    let _ = done.send(Err(Error::internal("logging in again needs `.method(...)` and MQTT 5")));
                    return;
                };
                let mut login = method.start();
                match login.first() {
                    Ok(data) => {
                        self.connection.login = Some(login);
                        self.again = Some(done);
                        self.login_step(Reason::REAUTHENTICATE, data);
                    }
                    Err(e) => {
                        let _ = done.send(Err(e));
                    }
                }
            }
        }
    }

    fn login_step(&mut self, reason: Reason, data: Vec<u8>) {
        let name = self.options.method.as_ref().map(|m| m.name());
        let properties = Properties { authentication_method: name, authentication_data: Some(data), ..Default::default() };
        self.put(&Packet::Auth { reason, properties });
    }

    /// Send what waits, as much as the server takes.
    fn pump(&mut self) {
        while self.out.len() < FULL && self.session.flights.len() < usize::from(self.connection.server.receive_maximum) {
            let Some(mut out) = self.session.queue.pop_front() else { return };
            // Whoever sent it does not wait for it any more.
            if out.done.as_ref().is_some_and(|d| d.is_closed()) {
                continue;
            }
            if let Err(e) = self.ready_to_send(&mut out) {
                finish(*out, Err(e));
                continue;
            }
            if out.publish.qos == QoS::AtMostOnce {
                self.send(&out.publish);
                finish(*out, Ok(Sent { reason: Reason::SUCCESS }));
                continue;
            }
            let Some(id) = self.session.packet_id() else {
                self.session.queue.push_front(out);
                return;
            };
            out.publish.id = id;
            self.send(&out.publish);
            self.session.flights.push_back(Flight { id, out, received: false });
        }
    }

    /// Whether the server takes this message.
    fn ready_to_send(&self, out: &mut Outgoing) -> Result<()> {
        let server = &self.connection.server;
        let publish = &mut out.publish;
        if publish.retain && !server.retain {
            return Err(Error::unavailable("the MQTT server keeps no messages: remove `.retain()`"));
        }
        if publish.qos > server.maximum_qos {
            return Err(Error::unavailable(format!("the MQTT server takes messages with at most QoS {}", server.maximum_qos as u8)));
        }
        if let Some(expiry) = publish.properties.message_expiry {
            let waited = out.since.elapsed();
            if waited >= Duration::from_secs(u64::from(expiry)) {
                return Err(Error::unavailable(format!("the message for `{}` expired before it could be sent", publish.topic)));
            }
            publish.properties.message_expiry = Some(seconds(Duration::from_secs(u64::from(expiry)) - waited));
            out.since = Instant::now();
        }
        if self.version == Version::V3 {
            publish.properties = Properties::default();
        }
        let p = &publish.properties;
        let extra: usize = p.user.iter().map(|(k, v)| k.len() + v.len() + 5).sum::<usize>()
            + p.content_type.as_ref().map_or(0, |t| t.len() + 3)
            + p.response_topic.as_ref().map_or(0, |t| t.len() + 3)
            + p.correlation_data.as_ref().map_or(0, |t| t.len() + 3);
        let size = publish.payload.len() + publish.topic.len() + extra + 24;
        if size > server.max_packet_size.min(268_435_455) as usize {
            return Err(Error::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("the message for `{}` is larger than the {} bytes the MQTT server takes", publish.topic, server.max_packet_size),
            ));
        }
        Ok(())
    }

    fn send(&mut self, publish: &Publish) {
        let most = usize::from(self.connection.server.topic_aliases);
        if most == 0 {
            return self.put(&Packet::Publish(publish.clone()));
        }
        let mut short = publish.clone();
        match self.our_aliases.get(&publish.topic) {
            Some(alias) => {
                short.properties.topic_alias = Some(*alias);
                short.topic.clear();
            }
            None if self.our_aliases.len() < most => {
                let alias = self.our_aliases.len() as u16 + 1;
                self.our_aliases.insert(publish.topic.clone(), alias);
                short.properties.topic_alias = Some(alias);
            }
            None => {}
        }
        self.put(&Packet::Publish(short));
    }

    fn receive(&mut self, packet: Packet) -> Result<(), Lost> {
        match packet {
            Packet::Publish(publish) => self.message(publish)?,
            Packet::Ack { kind: AckKind::Pubrel, id, .. } => {
                let known = self.session.received.remove(&id);
                self.put(&Packet::ack(AckKind::Pubcomp, id, if known { Reason::SUCCESS } else { Reason::ID_NOT_FOUND }));
            }
            Packet::Ack { kind, id, reason, properties } => self.confirmed(kind, id, reason, &properties),
            Packet::Suback { id, reasons, properties } => {
                self.session.used.remove(&id);
                let Some(at) = self.session.entries.iter().position(|e| e.asked == Some(id)) else { return Ok(()) };
                let entry = &mut self.session.entries[at];
                entry.asked = None;
                let waiting = std::mem::take(&mut entry.waiting);
                let reason = reasons.first().copied().unwrap_or(Reason::UNSPECIFIED);
                match QoS::read(reason.0) {
                    Some(qos) => {
                        for listener in &mut entry.listeners {
                            listener.fresh = !listener.settled;
                            listener.settled = true;
                        }
                        waiting.into_iter().for_each(|w| drop(w.send(Ok(qos))));
                    }
                    None => {
                        let entry = self.session.entries.remove(at);
                        let more = properties.reason.map(|r| format!(" ({r})")).unwrap_or_default();
                        let why = format!("the MQTT server refused the subscription to `{}`: {}{more}", entry.filter.path, reason.text());
                        tracing::error!("{why}");
                        let status = if reason == Reason::NOT_AUTHORIZED { StatusCode::FORBIDDEN } else { StatusCode::SERVICE_UNAVAILABLE };
                        waiting.into_iter().for_each(|w| drop(w.send(Err(Error::new(status, why.clone())))));
                    }
                }
            }
            Packet::Unsuback { id, .. } => {
                if let Some(entry) = self.session.entries.iter_mut().find(|e| e.leaving == Some(id)) {
                    entry.ends = Some(Instant::now() + QUIET);
                }
                self.session.used.remove(&id);
            }
            Packet::Auth { reason, properties } => self.login(reason, properties)?,
            Packet::Disconnect { reason, properties } => return Err(bye(reason, properties)),
            Packet::Pingresp => {}
            _ => return Err(Lost::Again("the server sent a packet that only clients send".into())),
        }
        Ok(())
    }

    fn login(&mut self, reason: Reason, properties: Properties) -> Result<(), Lost> {
        let (Some(mut login), true) = (self.connection.login.take(), self.again.is_some()) else {
            return Err(Lost::Again("the server asks for a login that was not started".into()));
        };
        if reason == Reason::CONTINUE_AUTHENTICATION {
            let data = properties.authentication_data.unwrap_or_default();
            self.step = Some(Box::pin(async move {
                let next = login.next(data).await;
                (login, next)
            }));
            return Ok(());
        }
        let result = login.finish(properties.authentication_data);
        self.connection.login = Some(login);
        if let Some(again) = self.again.take() {
            let _ = again.send(result);
        }
        Ok(())
    }

    fn confirmed(&mut self, kind: AckKind, id: u16, reason: Reason, properties: &Properties) {
        let Some(at) = self.session.flights.iter().position(|f| f.id == id) else {
            if kind == AckKind::Pubrec && !reason.is_error() {
                self.put(&Packet::ack(AckKind::Pubrel, id, Reason::ID_NOT_FOUND));
            }
            return;
        };
        let flight = &mut self.session.flights[at];
        let right = match flight.out.publish.qos {
            QoS::ExactlyOnce => kind == if flight.received { AckKind::Pubcomp } else { AckKind::Pubrec },
            _ => kind == AckKind::Puback,
        };
        if !right {
            if kind == AckKind::Pubrec {
                self.put(&Packet::ack(AckKind::Pubrel, id, Reason::SUCCESS));
            }
            return;
        }
        if kind == AckKind::Pubrec && !reason.is_error() {
            flight.received = true;
            self.put(&Packet::ack(AckKind::Pubrel, id, Reason::SUCCESS));
            return;
        }
        self.session.used.remove(&id);
        let Some(flight) = self.session.flights.remove(at) else { return };
        let result = if reason.is_error() && kind != AckKind::Pubcomp {
            let more = properties.reason.as_ref().map(|r| format!(" ({r})")).unwrap_or_default();
            let status = if reason == Reason::NOT_AUTHORIZED { StatusCode::FORBIDDEN } else { StatusCode::SERVICE_UNAVAILABLE };
            let why = format!("the MQTT server refused the message for `{}`: {}{more}", flight.out.publish.topic, reason.text());
            Err(Error::new(status, why))
        } else {
            Ok(Sent { reason })
        };
        finish(*flight.out, result);
    }

    fn message(&mut self, mut publish: Publish) -> Result<(), Lost> {
        if let Some(alias) = publish.properties.topic_alias.take() {
            if alias == 0 || alias > self.options.aliases {
                return Err(Lost::Again("the server sent a topic alias that is not valid".into()));
            }
            if publish.topic.is_empty() {
                let Some(topic) = self.their_aliases.get(&alias) else {
                    return Err(Lost::Again("the server sent a topic alias that is not known".into()));
                };
                publish.topic = topic.clone();
            } else {
                self.their_aliases.insert(alias, publish.topic.clone());
            }
        }
        let (id, qos) = (publish.id, publish.qos);
        if qos != QoS::AtMostOnce {
            if self.version == Version::V5 && self.confirm.len() >= usize::from(self.options.receive_maximum) {
                return Err(Lost::Again("the server sent more messages than were asked for".into()));
            }
            if qos == QoS::ExactlyOnce && !self.session.received.insert(id) {
                // It was given to the app on an earlier connection.
                if !self.confirm.iter().any(|(i, ..)| *i == id) {
                    self.confirm.push_back((id, qos, true));
                    self.confirm_handled();
                }
                return Ok(());
            }
            self.confirm.push_back((id, qos, false));
        }
        let done = (qos != QoS::AtMostOnce).then(|| Arc::new(Done { id, connection: self.number, tell: self.tell.clone() }));
        let ids = std::mem::take(&mut publish.properties.subscription_ids);
        let message = Message {
            topic: publish.topic,
            data: publish.payload,
            qos,
            retained: publish.retain,
            again: publish.dup,
            properties: publish.properties,
        };
        let exact = self.session.entries.iter().any(|e| ids.contains(&e.id));
        let mut known = false;
        for entry in &mut self.session.entries {
            let wanted = match exact {
                true => ids.contains(&entry.id),
                false => covers(crate::topic::split_share(&entry.filter.path).map_or("", |(_, f)| f), &message.topic),
            };
            if !wanted {
                continue;
            }
            known = true;
            if let Some(ends) = &mut entry.ends {
                *ends = Instant::now() + QUIET;
            }
            let news = !message.retained || entry.filter.retain_as_published;
            for listener in entry.listeners.iter().filter(|l| news || l.fresh) {
                if qos == QoS::AtMostOnce {
                    if listener.waiting.load(Ordering::Relaxed) >= MOST_WAITING {
                        tracing::warn!("a message on `{}` is dropped: {MOST_WAITING} wait already", message.topic);
                        continue;
                    }
                    listener.waiting.fetch_add(1, Ordering::Relaxed);
                }
                let _ = listener.to.send(Delivery { message: message.clone(), done: done.clone() });
            }
        }
        if !known && done.is_some() && self.connection.server.session_present && self.session.claim_until.is_some() {
            self.session.unclaimed.push_back(Unclaimed { message, done });
        }
        Ok(())
    }

    fn handled(&mut self, id: u16) {
        if let Some(entry) = self.confirm.iter_mut().find(|(i, _, handled)| *i == id && !handled) {
            entry.2 = true;
        }
        self.confirm_handled();
    }

    /// Confirmations go out in the order the messages came.
    fn confirm_handled(&mut self) {
        while let Some((id, qos, true)) = self.confirm.front().copied() {
            self.confirm.pop_front();
            let kind = if qos == QoS::AtLeastOnce { AckKind::Puback } else { AckKind::Pubrec };
            self.put(&Packet::ack(kind, id, Reason::SUCCESS));
        }
    }
}

fn finish(out: Outgoing, result: Result<Sent>) {
    match out.done {
        Some(done) => drop(done.send(result)),
        None => {
            if let Err(e) = result {
                tracing::error!("a message could not be sent: {}", e.message());
            }
        }
    }
}

fn bye(reason: Reason, properties: Properties) -> Lost {
    if matches!(reason, Reason::USE_ANOTHER_SERVER | Reason::SERVER_MOVED) {
        if let Some(to) = properties.server_reference {
            return Lost::Moved(to);
        }
    }
    let more = properties.reason.map(|r| format!(" ({r})")).unwrap_or_default();
    Lost::Again(format!("the server ended the connection: {}{more}", reason.text()))
}
