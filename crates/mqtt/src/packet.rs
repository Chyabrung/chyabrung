//! The packets of MQTT 3.1.1 and 5, as bytes and back.

use crate::topic::{is_filter, is_topic};
use bytes::{Buf, BufMut, Bytes, BytesMut};
use std::fmt;

/// How hard both sides try to deliver a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, serde::Serialize, serde::Deserialize)]
pub enum QoS {
    /// 0: sent once, and perhaps lost.
    #[default]
    AtMostOnce = 0,
    /// 1: sent until it is confirmed, so it can arrive twice.
    AtLeastOnce = 1,
    /// 2: arrives exactly once. The slowest.
    ExactlyOnce = 2,
}

impl QoS {
    pub(crate) fn read(number: u8) -> Option<Self> {
        Some(match number {
            0 => Self::AtMostOnce,
            1 => Self::AtLeastOnce,
            2 => Self::ExactlyOnce,
            _ => return None,
        })
    }
}

/// From a number: `0`, `1` or `2`. Larger numbers mean `2`.
impl From<u8> for QoS {
    fn from(number: u8) -> Self {
        Self::read(number).unwrap_or(Self::ExactlyOnce)
    }
}

/// The version of MQTT a connection speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, PartialOrd, Ord)]
pub enum Version {
    /// MQTT 3.1.1, for older brokers and devices.
    V3,
    /// MQTT 5.
    #[default]
    V5,
}

/// Why something was refused, or how it went: the reason codes of MQTT 5.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Reason(pub u8);

macro_rules! reasons {
    ($($name:ident = $code:literal, $text:literal;)*) => {
        #[allow(missing_docs)]
        impl Reason {
            $(pub const $name: Reason = Reason($code);)*

            /// What it means, in words.
            pub fn text(self) -> &'static str {
                match self.0 {
                    $($code => $text,)*
                    _ => "unknown reason",
                }
            }
        }
    };
}

reasons! {
    SUCCESS = 0x00, "success";
    DISCONNECT_WITH_WILL = 0x04, "disconnect with will message";
    NO_MATCHING_SUBSCRIBERS = 0x10, "nobody listens";
    NO_SUBSCRIPTION = 0x11, "there was no such subscription";
    CONTINUE_AUTHENTICATION = 0x18, "continue the login";
    REAUTHENTICATE = 0x19, "log in again";
    UNSPECIFIED = 0x80, "unspecified error";
    MALFORMED = 0x81, "a packet could not be read";
    PROTOCOL_ERROR = 0x82, "protocol error";
    IMPLEMENTATION_ERROR = 0x83, "the other side can't do this";
    UNSUPPORTED_VERSION = 0x84, "this version of MQTT is not supported";
    BAD_CLIENT_ID = 0x85, "the client id is not accepted";
    BAD_LOGIN = 0x86, "wrong user name or password";
    NOT_AUTHORIZED = 0x87, "not allowed";
    SERVER_UNAVAILABLE = 0x88, "the server is not available";
    SERVER_BUSY = 0x89, "the server is busy";
    BANNED = 0x8A, "blocked";
    SHUTTING_DOWN = 0x8B, "the server is shutting down";
    BAD_AUTHENTICATION_METHOD = 0x8C, "this kind of login is not supported";
    KEEP_ALIVE_TIMEOUT = 0x8D, "nothing arrived for too long";
    TAKEN_OVER = 0x8E, "another connection uses the same client id";
    BAD_FILTER = 0x8F, "this topic filter is not accepted";
    BAD_TOPIC = 0x90, "this topic is not accepted";
    ID_IN_USE = 0x91, "the packet id is in use";
    ID_NOT_FOUND = 0x92, "the packet id is not known";
    RECEIVE_MAXIMUM_EXCEEDED = 0x93, "too many unconfirmed messages";
    BAD_TOPIC_ALIAS = 0x94, "the topic alias is not valid";
    PACKET_TOO_LARGE = 0x95, "the packet is too large";
    RATE_TOO_HIGH = 0x96, "too many messages";
    QUOTA_EXCEEDED = 0x97, "a limit was reached";
    ADMINISTRATIVE = 0x98, "disconnected by an administrator";
    BAD_PAYLOAD = 0x99, "the payload does not fit its format";
    NO_RETAIN = 0x9A, "retained messages are not supported";
    NO_SUCH_QOS = 0x9B, "this QoS is not supported";
    USE_ANOTHER_SERVER = 0x9C, "use another server";
    SERVER_MOVED = 0x9D, "the server moved";
    NO_SHARED = 0x9E, "shared subscriptions are not supported";
    RATE_OF_CONNECTIONS = 0x9F, "too many new connections";
    MAXIMUM_CONNECT_TIME = 0xA0, "the connection reached its longest time";
    NO_SUBSCRIPTION_IDS = 0xA1, "subscription identifiers are not supported";
    NO_WILDCARDS = 0xA2, "wildcards are not supported";
}

impl Reason {
    /// Whether it is an error.
    pub fn is_error(self) -> bool {
        self.0 >= 0x80
    }

    /// The code a 3.1.1 client gets when its connection is refused.
    pub(crate) fn for_v3(self) -> u8 {
        match self {
            Self::SUCCESS => 0,
            Self::UNSUPPORTED_VERSION => 1,
            Self::BAD_CLIENT_ID => 2,
            Self::BAD_LOGIN => 4,
            Self::NOT_AUTHORIZED | Self::BANNED | Self::BAD_AUTHENTICATION_METHOD => 5,
            _ => 3,
        }
    }

    pub(crate) fn from_v3(code: u8) -> Self {
        match code {
            0 => Self::SUCCESS,
            1 => Self::UNSUPPORTED_VERSION,
            2 => Self::BAD_CLIENT_ID,
            3 => Self::SERVER_UNAVAILABLE,
            4 => Self::BAD_LOGIN,
            5 => Self::NOT_AUTHORIZED,
            _ => Self::UNSPECIFIED,
        }
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (0x{:02X})", self.text(), self.0)
    }
}

impl fmt::Debug for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// The extra values an MQTT 5 packet can carry. Each packet uses a few of them.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
#[allow(missing_docs)]
pub struct Properties {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload_format: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_expiry: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_topic: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub correlation_data: Option<Vec<u8>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub subscription_ids: Vec<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_expiry: Option<u32>,
    #[serde(skip)]
    pub assigned_client_id: Option<String>,
    #[serde(skip)]
    pub server_keep_alive: Option<u16>,
    #[serde(skip)]
    pub authentication_method: Option<String>,
    #[serde(skip)]
    pub authentication_data: Option<Vec<u8>>,
    #[serde(skip)]
    pub request_problem_information: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub will_delay: Option<u32>,
    #[serde(skip)]
    pub request_response_information: Option<u8>,
    #[serde(skip)]
    pub response_information: Option<String>,
    #[serde(skip)]
    pub server_reference: Option<String>,
    #[serde(skip)]
    pub reason: Option<String>,
    #[serde(skip)]
    pub receive_maximum: Option<u16>,
    #[serde(skip)]
    pub topic_alias_maximum: Option<u16>,
    #[serde(skip)]
    pub topic_alias: Option<u16>,
    #[serde(skip)]
    pub maximum_qos: Option<u8>,
    #[serde(skip)]
    pub retain_available: Option<u8>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub user: Vec<(String, String)>,
    #[serde(skip)]
    pub maximum_packet_size: Option<u32>,
    #[serde(skip)]
    pub wildcards_available: Option<u8>,
    #[serde(skip)]
    pub subscription_ids_available: Option<u8>,
    #[serde(skip)]
    pub shared_available: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Will {
    pub topic: String,
    #[serde(skip)]
    pub payload: Bytes,
    pub qos: QoS,
    pub retain: bool,
    pub properties: Properties,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Connect {
    pub version: Version,
    pub client_id: String,
    pub clean: bool,
    pub keep_alive: u16,
    pub will: Option<Will>,
    pub user: Option<String>,
    pub password: Option<Bytes>,
    pub properties: Properties,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Publish {
    pub dup: bool,
    pub qos: QoS,
    pub retain: bool,
    pub topic: String,
    /// `0` with QoS 0.
    pub id: u16,
    pub properties: Properties,
    pub payload: Bytes,
}

/// When to send retained messages to a new subscription.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum RetainHandling {
    /// Each time it is made.
    #[default]
    Always = 0,
    /// Only when it did not exist yet.
    IfNew = 1,
    /// Never.
    Never = 2,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Filter {
    pub path: String,
    pub qos: QoS,
    pub no_local: bool,
    pub retain_as_published: bool,
    pub retain_handling: RetainHandling,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AckKind {
    Puback = 4,
    Pubrec = 5,
    Pubrel = 6,
    Pubcomp = 7,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Packet {
    Connect(Box<Connect>),
    Connack { session_present: bool, reason: Reason, properties: Box<Properties> },
    Publish(Publish),
    Ack { kind: AckKind, id: u16, reason: Reason, properties: Properties },
    Subscribe { id: u16, properties: Properties, filters: Vec<Filter> },
    Suback { id: u16, properties: Properties, reasons: Vec<Reason> },
    Unsubscribe { id: u16, properties: Properties, filters: Vec<String> },
    Unsuback { id: u16, properties: Properties, reasons: Vec<Reason> },
    Pingreq,
    Pingresp,
    Disconnect { reason: Reason, properties: Properties },
    Auth { reason: Reason, properties: Properties },
}

impl Packet {
    pub(crate) fn ack(kind: AckKind, id: u16, reason: Reason) -> Self {
        Self::Ack { kind, id, reason, properties: Properties::default() }
    }

    pub(crate) fn disconnect(reason: Reason) -> Self {
        Self::Disconnect { reason, properties: Properties::default() }
    }
}

/// The bytes are not MQTT, or not allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Malformed(pub Reason, pub &'static str);

impl fmt::Display for Malformed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.0.text(), self.1)
    }
}

type Read<T> = Result<T, Malformed>;

fn bad<T>(why: &'static str) -> Read<T> {
    Err(Malformed(Reason::MALFORMED, why))
}

fn wrong<T>(why: &'static str) -> Read<T> {
    Err(Malformed(Reason::PROTOCOL_ERROR, why))
}

fn u8(from: &mut Bytes) -> Read<u8> {
    if from.is_empty() { bad("it ends too early") } else { Ok(from.get_u8()) }
}

fn u16(from: &mut Bytes) -> Read<u16> {
    if from.len() < 2 { bad("it ends too early") } else { Ok(from.get_u16()) }
}

fn u32(from: &mut Bytes) -> Read<u32> {
    if from.len() < 4 { bad("it ends too early") } else { Ok(from.get_u32()) }
}

fn binary(from: &mut Bytes) -> Read<Bytes> {
    let len = usize::from(u16(from)?);
    if from.len() < len { bad("it ends too early") } else { Ok(from.split_to(len)) }
}

fn text(from: &mut Bytes) -> Read<String> {
    match String::from_utf8(binary(from)?.to_vec()) {
        Ok(text) if !text.contains('\0') => Ok(text),
        _ => bad("a text is not UTF-8"),
    }
}

fn number(from: &mut Bytes) -> Read<u32> {
    let mut value = 0;
    for shift in [0, 7, 14, 21] {
        let byte = u8(from)?;
        value |= u32::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return if shift > 0 && byte == 0 { bad("a number is longer than it needs to be") } else { Ok(value) };
        }
    }
    bad("a number is too long")
}

fn packet_id(from: &mut Bytes) -> Read<u16> {
    match u16(from)? {
        0 => wrong("a packet id is 0"),
        id => Ok(id),
    }
}

fn put_number(mut value: u32, to: &mut BytesMut) {
    loop {
        let byte = (value & 0x7F) as u8;
        value >>= 7;
        to.put_u8(if value > 0 { byte | 0x80 } else { byte });
        if value == 0 {
            return;
        }
    }
}

fn put_binary(data: &[u8], to: &mut BytesMut) {
    // Callers check; a longer one is cut instead of breaking the stream.
    let data = &data[..data.len().min(65_535)];
    to.put_u16(data.len() as u16);
    to.put_slice(data);
}

fn put_text(text: &str, to: &mut BytesMut) {
    let mut end = text.len().min(65_535);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    put_binary(&text.as_bytes()[..end], to);
}

/// Which packets a property may be in.
mod within {
    pub const CONNECT: u16 = 1;
    pub const CONNACK: u16 = 1 << 1;
    pub const PUBLISH: u16 = 1 << 2;
    pub const ACK: u16 = 1 << 3;
    pub const SUBSCRIBE: u16 = 1 << 4;
    pub const SUBACK: u16 = 1 << 5;
    pub const UNSUBSCRIBE: u16 = 1 << 6;
    pub const DISCONNECT: u16 = 1 << 7;
    pub const AUTH: u16 = 1 << 8;
    pub const WILL: u16 = 1 << 9;
    pub const ALL: u16 = 0xFFFF;
}

use within::*;

const REASON_IN: u16 = CONNACK | ACK | SUBACK | DISCONNECT | AUTH;

fn allowed(id: u8) -> u16 {
    match id {
        0x01 | 0x02 | 0x03 | 0x08 | 0x09 => PUBLISH | WILL,
        0x0B => PUBLISH | SUBSCRIBE,
        0x11 => CONNECT | CONNACK | DISCONNECT,
        0x15 | 0x16 => CONNECT | CONNACK | AUTH,
        0x12 | 0x13 | 0x1A | 0x24 | 0x25 | 0x28 | 0x29 | 0x2A => CONNACK,
        0x17 | 0x19 => CONNECT,
        0x18 => WILL,
        0x1C => CONNACK | DISCONNECT,
        0x1F => REASON_IN,
        0x21 | 0x22 | 0x27 => CONNECT | CONNACK,
        0x23 => PUBLISH,
        0x26 => ALL,
        _ => 0,
    }
}

fn once<T>(slot: &mut Option<T>, value: T) -> Read<()> {
    match slot.replace(value) {
        Some(_) => wrong("a property is there twice"),
        None => Ok(()),
    }
}

fn flag(from: &mut Bytes) -> Read<u8> {
    match u8(from)? {
        v @ 0..=1 => Ok(v),
        _ => wrong("a property has a value that does not exist"),
    }
}

impl Properties {
    fn read(version: Version, packet: u16, from: &mut Bytes) -> Read<Self> {
        let mut all = Self::default();
        if version == Version::V3 {
            return Ok(all);
        }
        let len = number(from)? as usize;
        if from.len() < len {
            return bad("it ends too early");
        }
        let from = &mut from.split_to(len);
        while !from.is_empty() {
            let id = u8(from)?;
            if allowed(id) & packet == 0 {
                return if allowed(id) == 0 { bad("a property is not known") } else { wrong("a property does not belong there") };
            }
            match id {
                0x01 => once(&mut all.payload_format, flag(from)?)?,
                0x02 => once(&mut all.message_expiry, u32(from)?)?,
                0x03 => once(&mut all.content_type, text(from)?)?,
                0x08 => {
                    let topic = text(from)?;
                    if !is_topic(&topic) {
                        return wrong("the response topic is not a topic");
                    }
                    once(&mut all.response_topic, topic)?;
                }
                0x09 => once(&mut all.correlation_data, binary(from)?.to_vec())?,
                0x0B => match number(from)? {
                    0 => return wrong("a subscription identifier is 0"),
                    _ if packet == SUBSCRIBE && !all.subscription_ids.is_empty() => return wrong("a property is there twice"),
                    id => all.subscription_ids.push(id),
                },
                0x11 => once(&mut all.session_expiry, u32(from)?)?,
                0x12 => once(&mut all.assigned_client_id, text(from)?)?,
                0x13 => once(&mut all.server_keep_alive, u16(from)?)?,
                0x15 => once(&mut all.authentication_method, text(from)?)?,
                0x16 => once(&mut all.authentication_data, binary(from)?.to_vec())?,
                0x17 => once(&mut all.request_problem_information, flag(from)?)?,
                0x18 => once(&mut all.will_delay, u32(from)?)?,
                0x19 => once(&mut all.request_response_information, flag(from)?)?,
                0x1A => once(&mut all.response_information, text(from)?)?,
                0x1C => once(&mut all.server_reference, text(from)?)?,
                0x1F => once(&mut all.reason, text(from)?)?,
                0x21 => match u16(from)? {
                    0 => return wrong("the receive maximum is 0"),
                    n => once(&mut all.receive_maximum, n)?,
                },
                0x22 => once(&mut all.topic_alias_maximum, u16(from)?)?,
                0x23 => once(&mut all.topic_alias, u16(from)?)?,
                0x24 => once(&mut all.maximum_qos, flag(from)?)?,
                0x25 => once(&mut all.retain_available, flag(from)?)?,
                0x26 => {
                    let key = text(from)?;
                    all.user.push((key, text(from)?));
                }
                0x27 => match u32(from)? {
                    0 => return wrong("the maximum packet size is 0"),
                    n => once(&mut all.maximum_packet_size, n)?,
                },
                0x28 => once(&mut all.wildcards_available, flag(from)?)?,
                0x29 => once(&mut all.subscription_ids_available, flag(from)?)?,
                0x2A => once(&mut all.shared_available, flag(from)?)?,
                _ => return bad("a property is not known"),
            }
        }
        Ok(all)
    }

    fn write(&self, version: Version, to: &mut BytesMut) {
        if version == Version::V3 {
            return;
        }
        let mut b = BytesMut::new();
        macro_rules! put {
            ($id:literal, $field:ident, $v:ident => $write:expr) => {
                if let Some($v) = &self.$field {
                    b.put_u8($id);
                    $write;
                }
            };
        }
        put!(0x01, payload_format, v => b.put_u8(*v));
        put!(0x02, message_expiry, v => b.put_u32(*v));
        put!(0x03, content_type, v => put_text(v, &mut b));
        put!(0x08, response_topic, v => put_text(v, &mut b));
        put!(0x09, correlation_data, v => put_binary(v, &mut b));
        for id in &self.subscription_ids {
            b.put_u8(0x0B);
            put_number(*id, &mut b);
        }
        put!(0x11, session_expiry, v => b.put_u32(*v));
        put!(0x12, assigned_client_id, v => put_text(v, &mut b));
        put!(0x13, server_keep_alive, v => b.put_u16(*v));
        put!(0x15, authentication_method, v => put_text(v, &mut b));
        put!(0x16, authentication_data, v => put_binary(v, &mut b));
        put!(0x17, request_problem_information, v => b.put_u8(*v));
        put!(0x18, will_delay, v => b.put_u32(*v));
        put!(0x19, request_response_information, v => b.put_u8(*v));
        put!(0x1A, response_information, v => put_text(v, &mut b));
        put!(0x1C, server_reference, v => put_text(v, &mut b));
        put!(0x1F, reason, v => put_text(v, &mut b));
        put!(0x21, receive_maximum, v => b.put_u16(*v));
        put!(0x22, topic_alias_maximum, v => b.put_u16(*v));
        put!(0x23, topic_alias, v => b.put_u16(*v));
        put!(0x24, maximum_qos, v => b.put_u8(*v));
        put!(0x25, retain_available, v => b.put_u8(*v));
        for (key, value) in &self.user {
            b.put_u8(0x26);
            put_text(key, &mut b);
            put_text(value, &mut b);
        }
        put!(0x27, maximum_packet_size, v => b.put_u32(*v));
        put!(0x28, wildcards_available, v => b.put_u8(*v));
        put!(0x29, subscription_ids_available, v => b.put_u8(*v));
        put!(0x2A, shared_available, v => b.put_u8(*v));
        put_number(b.len() as u32, to);
        to.put_slice(&b);
    }

    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Take one packet from the bytes that arrived. `None`: it is not complete yet.
/// A `CONNECT` names its own version.
pub(crate) fn decode(buffer: &mut BytesMut, version: Version, largest: usize) -> Read<Option<Packet>> {
    let mut len = 0usize;
    let mut header = 1;
    loop {
        let Some(byte) = buffer.get(header) else {
            return if header > 4 { bad("its length is too long") } else { Ok(None) };
        };
        len |= usize::from(byte & 0x7F) << (7 * (header - 1));
        header += 1;
        if byte & 0x80 == 0 {
            break;
        }
        if header > 4 {
            return bad("its length is too long");
        }
    }
    if header + len > largest {
        return Err(Malformed(Reason::PACKET_TOO_LARGE, "it is larger than allowed"));
    }
    if buffer.len() < header + len {
        return Ok(None);
    }
    let first = buffer[0];
    buffer.advance(header);
    let mut body = buffer.split_to(len).freeze();
    let packet = read(first, version, &mut body)?;
    if !body.is_empty() {
        return bad("it is longer than it should be");
    }
    Ok(Some(packet))
}

fn read(first: u8, version: Version, body: &mut Bytes) -> Read<Packet> {
    let (kind, flags) = (first >> 4, first & 0x0F);
    let expected = if matches!(kind, 6 | 8 | 10) { 2 } else { 0 };
    if kind != 3 && flags != expected {
        return bad("its flags are wrong");
    }
    Ok(match kind {
        1 => Packet::Connect(Box::new(connect(body)?)),
        2 => {
            let session_present = match u8(body)? {
                v @ 0..=1 => v == 1,
                _ => return bad("its flags are wrong"),
            };
            let code = u8(body)?;
            let reason = if version == Version::V3 { Reason::from_v3(code) } else { Reason(code) };
            Packet::Connack { session_present, reason, properties: Box::new(Properties::read(version, CONNACK, body)?) }
        }
        3 => {
            let Some(qos) = QoS::read((flags >> 1) & 3) else { return bad("a QoS does not exist") };
            let dup = flags & 8 != 0;
            if dup && qos == QoS::AtMostOnce {
                return bad("a message with QoS 0 can't be a repetition");
            }
            let topic = text(body)?;
            let id = if qos == QoS::AtMostOnce { 0 } else { packet_id(body)? };
            let properties = Properties::read(version, PUBLISH, body)?;
            let named = is_topic(&topic);
            if !(named || topic.is_empty() && properties.topic_alias.is_some()) {
                return Err(Malformed(Reason::BAD_TOPIC, "the topic is not valid"));
            }
            // A copy: a part of the buffer would keep all of it in memory.
            let payload = Bytes::copy_from_slice(&body.split_to(body.len()));
            Packet::Publish(Publish { dup, qos, retain: flags & 1 != 0, topic, id, properties, payload })
        }
        4..=7 => {
            let kind = [AckKind::Puback, AckKind::Pubrec, AckKind::Pubrel, AckKind::Pubcomp][usize::from(kind - 4)];
            let id = packet_id(body)?;
            let (reason, properties) = ending(version, ACK, body)?;
            Packet::Ack { kind, id, reason, properties }
        }
        8 => {
            let id = packet_id(body)?;
            let properties = Properties::read(version, SUBSCRIBE, body)?;
            let mut filters = Vec::new();
            while !body.is_empty() {
                let path = text(body)?;
                let options = u8(body)?;
                let Some(qos) = QoS::read(options & 3) else { return wrong("a QoS does not exist") };
                if options & 0xC0 != 0 || (version == Version::V3 && options & 0xFC != 0) {
                    return bad("the options of a subscription are wrong");
                }
                let retain_handling = match (options >> 4) & 3 {
                    0 => RetainHandling::Always,
                    1 => RetainHandling::IfNew,
                    2 => RetainHandling::Never,
                    _ => return wrong("the options of a subscription are wrong"),
                };
                filters.push(Filter { path, qos, no_local: options & 4 != 0, retain_as_published: options & 8 != 0, retain_handling });
            }
            if filters.is_empty() {
                return wrong("there is no topic to subscribe to");
            }
            Packet::Subscribe { id, properties, filters }
        }
        9 => {
            let id = packet_id(body)?;
            let properties = Properties::read(version, SUBACK, body)?;
            Packet::Suback { id, properties, reasons: body.split_to(body.len()).iter().map(|c| Reason(*c)).collect() }
        }
        10 => {
            let id = packet_id(body)?;
            let properties = Properties::read(version, UNSUBSCRIBE, body)?;
            let mut filters = Vec::new();
            while !body.is_empty() {
                filters.push(text(body)?);
            }
            if filters.is_empty() {
                return wrong("there is no topic to unsubscribe from");
            }
            Packet::Unsubscribe { id, properties, filters }
        }
        11 => {
            let id = packet_id(body)?;
            let properties = Properties::read(version, SUBACK, body)?;
            Packet::Unsuback { id, properties, reasons: body.split_to(body.len()).iter().map(|c| Reason(*c)).collect() }
        }
        12 => Packet::Pingreq,
        13 => Packet::Pingresp,
        14 => {
            let (reason, properties) = ending(version, DISCONNECT, body)?;
            Packet::Disconnect { reason, properties }
        }
        15 if version == Version::V5 => {
            let (reason, properties) = ending(version, AUTH, body)?;
            Packet::Auth { reason, properties }
        }
        _ => return bad("this kind of packet does not exist"),
    })
}

/// A reason and properties that may be left out.
fn ending(version: Version, packet: u16, body: &mut Bytes) -> Read<(Reason, Properties)> {
    if version == Version::V3 || body.is_empty() {
        return Ok((Reason::SUCCESS, Properties::default()));
    }
    let reason = Reason(u8(body)?);
    let properties = if body.is_empty() { Properties::default() } else { Properties::read(version, packet, body)? };
    Ok((reason, properties))
}

fn connect(body: &mut Bytes) -> Read<Connect> {
    let name = binary(body)?;
    let version = match (&name[..], u8(body)?) {
        (b"MQTT", 4) => Version::V3,
        (b"MQTT", 5) => Version::V5,
        (b"MQTT", _) | (b"MQIsdp", _) => return Err(Malformed(Reason::UNSUPPORTED_VERSION, "use MQTT 3.1.1 or 5")),
        _ => return bad("this is not MQTT"),
    };
    let flags = u8(body)?;
    let (has_will, retain) = (flags & 0x04 != 0, flags & 0x20 != 0);
    let (has_password, has_user) = (flags & 0x40 != 0, flags & 0x80 != 0);
    let Some(qos) = QoS::read((flags >> 3) & 3) else { return bad("a QoS does not exist") };
    if flags & 1 != 0 || (!has_will && (retain || qos != QoS::AtMostOnce)) || (version == Version::V3 && has_password && !has_user) {
        return bad("its flags are wrong");
    }
    let keep_alive = u16(body)?;
    let properties = Properties::read(version, CONNECT, body)?;
    if properties.authentication_data.is_some() && properties.authentication_method.is_none() {
        return wrong("login data needs a login method");
    }
    let client_id = text(body)?;
    let will = match has_will {
        true => {
            let properties = Properties::read(version, WILL, body)?;
            let topic = text(body)?;
            if !is_topic(&topic) {
                return Err(Malformed(Reason::BAD_TOPIC, "the topic of the last will is not valid"));
            }
            Some(Will { topic, payload: Bytes::copy_from_slice(&binary(body)?), qos, retain, properties })
        }
        false => None,
    };
    let user = if has_user { Some(text(body)?) } else { None };
    let password = if has_password { Some(binary(body)?) } else { None };
    Ok(Connect { version, client_id, clean: flags & 2 != 0, keep_alive, will, user, password, properties })
}

/// Write a packet.
pub(crate) fn encode(packet: &Packet, version: Version, to: &mut BytesMut) {
    let mut b = BytesMut::new();
    let mut payload: Option<&Bytes> = None;
    let first = match packet {
        Packet::Connect(c) => {
            put_text("MQTT", &mut b);
            b.put_u8(if c.version == Version::V3 { 4 } else { 5 });
            let will = c.will.as_ref().map_or(0, |w| 4 | (w.qos as u8) << 3 | u8::from(w.retain) << 5);
            b.put_u8(u8::from(c.clean) << 1 | will | u8::from(c.password.is_some()) << 6 | u8::from(c.user.is_some()) << 7);
            b.put_u16(c.keep_alive);
            c.properties.write(c.version, &mut b);
            put_text(&c.client_id, &mut b);
            if let Some(will) = &c.will {
                will.properties.write(c.version, &mut b);
                put_text(&will.topic, &mut b);
                put_binary(&will.payload, &mut b);
            }
            if let Some(user) = &c.user {
                put_text(user, &mut b);
            }
            if let Some(password) = &c.password {
                put_binary(password, &mut b);
            }
            0x10
        }
        Packet::Connack { session_present, reason, properties } => {
            b.put_u8(u8::from(*session_present));
            b.put_u8(if version == Version::V3 { reason.for_v3() } else { reason.0 });
            properties.write(version, &mut b);
            0x20
        }
        Packet::Publish(p) => {
            put_text(&p.topic, &mut b);
            if p.qos != QoS::AtMostOnce {
                b.put_u16(p.id);
            }
            p.properties.write(version, &mut b);
            payload = Some(&p.payload);
            0x30 | u8::from(p.dup) << 3 | (p.qos as u8) << 1 | u8::from(p.retain)
        }
        Packet::Ack { kind, id, reason, properties } => {
            b.put_u16(*id);
            put_ending(version, *reason, properties, &mut b);
            (*kind as u8) << 4 | if *kind == AckKind::Pubrel { 2 } else { 0 }
        }
        Packet::Subscribe { id, properties, filters } => {
            b.put_u16(*id);
            properties.write(version, &mut b);
            for f in filters {
                put_text(&f.path, &mut b);
                let extra = u8::from(f.no_local) << 2 | u8::from(f.retain_as_published) << 3 | (f.retain_handling as u8) << 4;
                b.put_u8(f.qos as u8 | if version == Version::V5 { extra } else { 0 });
            }
            0x82
        }
        Packet::Suback { id, properties, reasons } => {
            b.put_u16(*id);
            properties.write(version, &mut b);
            b.extend(reasons.iter().map(|r| if version == Version::V3 && r.is_error() { 0x80 } else { r.0 }));
            0x90
        }
        Packet::Unsubscribe { id, properties, filters } => {
            b.put_u16(*id);
            properties.write(version, &mut b);
            filters.iter().for_each(|f| put_text(f, &mut b));
            0xA2
        }
        Packet::Unsuback { id, properties, reasons } => {
            b.put_u16(*id);
            properties.write(version, &mut b);
            if version == Version::V5 {
                b.extend(reasons.iter().map(|r| r.0));
            }
            0xB0
        }
        Packet::Pingreq => 0xC0,
        Packet::Pingresp => 0xD0,
        Packet::Disconnect { reason, properties } => {
            put_ending(version, *reason, properties, &mut b);
            0xE0
        }
        Packet::Auth { reason, properties } => {
            put_ending(version, *reason, properties, &mut b);
            0xF0
        }
    };
    to.put_u8(first);
    put_number((b.len() + payload.map_or(0, Bytes::len)) as u32, to);
    to.put_slice(&b);
    if let Some(payload) = payload {
        to.put_slice(payload);
    }
}

fn put_ending(version: Version, reason: Reason, properties: &Properties, to: &mut BytesMut) {
    if version == Version::V5 && !(reason == Reason::SUCCESS && properties.is_empty()) {
        to.put_u8(reason.0);
        properties.write(version, to);
    }
}

/// Whether everything in it fits the two bytes MQTT has for a length.
pub(crate) fn fits(properties: &Properties) -> bool {
    let text = |t: &Option<String>| t.as_ref().is_none_or(|t| t.len() <= 65_535 && !t.contains('\0'));
    text(&properties.content_type)
        && text(&properties.response_topic)
        && properties.correlation_data.as_ref().is_none_or(|d| d.len() <= 65_535)
        && properties.user.iter().all(|(k, v)| k.len().max(v.len()) <= 65_535 && !k.contains('\0') && !v.contains('\0'))
}

/// A filter of a subscription, with its group taken off, that is allowed.
pub(crate) fn good_filter(path: &str) -> Option<(Option<&str>, &str)> {
    crate::topic::split_share(path).filter(|(_, filter)| is_filter(filter))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn there_and_back(packet: &Packet, version: Version) {
        let mut b = BytesMut::new();
        encode(packet, version, &mut b);
        for cut in 0..b.len() {
            let mut part = BytesMut::from(&b[..cut]);
            assert_eq!(decode(&mut part, version, 1 << 20), Ok(None), "cut at {cut}: {packet:?}");
        }
        assert_eq!(decode(&mut b, version, 1 << 20).unwrap().as_ref(), Some(packet));
        assert!(b.is_empty());
    }

    fn full(packet: u16) -> Properties {
        let text = || Some("ä".to_string());
        let on = |id: u8| allowed(id) & packet != 0;
        Properties {
            payload_format: on(0x01).then_some(1),
            message_expiry: on(0x02).then_some(7),
            content_type: on(0x03).then(text).flatten(),
            response_topic: on(0x08).then(text).flatten(),
            correlation_data: on(0x09).then(|| vec![0, 1]),
            subscription_ids: if packet == PUBLISH { vec![1, 200_000] } else if packet == SUBSCRIBE { vec![300] } else { vec![] },
            session_expiry: on(0x11).then_some(u32::MAX),
            assigned_client_id: on(0x12).then(text).flatten(),
            server_keep_alive: on(0x13).then_some(3),
            authentication_method: on(0x15).then(text).flatten(),
            authentication_data: on(0x16).then(|| vec![9]),
            request_problem_information: on(0x17).then_some(0),
            will_delay: on(0x18).then_some(5),
            request_response_information: on(0x19).then_some(1),
            response_information: on(0x1A).then(text).flatten(),
            server_reference: on(0x1C).then(text).flatten(),
            reason: on(0x1F).then(text).flatten(),
            receive_maximum: on(0x21).then_some(2),
            topic_alias_maximum: on(0x22).then_some(3),
            topic_alias: on(0x23).then_some(4),
            maximum_qos: on(0x24).then_some(1),
            retain_available: on(0x25).then_some(0),
            user: vec![("a".into(), "b".into()), ("a".into(), "c".into())],
            maximum_packet_size: on(0x27).then_some(99),
            wildcards_available: on(0x28).then_some(0),
            subscription_ids_available: on(0x29).then_some(1),
            shared_available: on(0x2A).then_some(1),
        }
    }

    fn samples(version: Version) -> Vec<Packet> {
        let p = |packet| if version == Version::V5 { full(packet) } else { Properties::default() };
        let r = |r: Reason| if version == Version::V5 { r } else { Reason::SUCCESS };
        let filter = Filter {
            path: "a/#".into(),
            qos: QoS::ExactlyOnce,
            no_local: version == Version::V5,
            retain_as_published: version == Version::V5,
            retain_handling: if version == Version::V5 { RetainHandling::Never } else { RetainHandling::Always },
        };
        let will = Will { topic: "w".into(), payload: "x".into(), qos: QoS::AtLeastOnce, retain: true, properties: p(WILL) };
        let mut all = vec![
            Packet::Connect(Box::new(Connect {
                version,
                client_id: "c".into(),
                clean: true,
                keep_alive: 30,
                will: Some(will),
                user: Some("u".into()),
                password: Some("p".into()),
                properties: p(CONNECT),
            })),
            Packet::Connack { session_present: true, reason: Reason::BAD_LOGIN, properties: Box::new(p(CONNACK)) },
            Packet::Publish(Publish { dup: true, qos: QoS::ExactlyOnce, retain: true, topic: "a/b".into(), id: 9, properties: p(PUBLISH), payload: vec![7; 300].into() }),
            Packet::Publish(Publish { dup: false, qos: QoS::AtMostOnce, retain: false, topic: "a".into(), id: 0, properties: p(PUBLISH), payload: Bytes::new() }),
            Packet::Subscribe { id: 1, properties: p(SUBSCRIBE), filters: vec![filter.clone(), filter] },
            Packet::Suback { id: 1, properties: p(SUBACK), reasons: vec![Reason(2), Reason(0x80)] },
            Packet::Unsubscribe { id: 2, properties: p(UNSUBSCRIBE), filters: vec!["a/#".into()] },
            Packet::Unsuback { id: 2, properties: p(SUBACK), reasons: if version == Version::V5 { vec![Reason(0x11)] } else { vec![] } },
            Packet::Pingreq,
            Packet::Pingresp,
            Packet::Disconnect { reason: r(Reason::SERVER_MOVED), properties: p(DISCONNECT) },
            Packet::disconnect(Reason::SUCCESS),
        ];
        for kind in [AckKind::Puback, AckKind::Pubrec, AckKind::Pubrel, AckKind::Pubcomp] {
            all.push(Packet::Ack { kind, id: 8, reason: r(Reason::ID_NOT_FOUND), properties: p(ACK) });
            all.push(Packet::ack(kind, 8, Reason::SUCCESS));
        }
        if version == Version::V5 {
            all.push(Packet::Auth { reason: Reason::CONTINUE_AUTHENTICATION, properties: p(AUTH) });
        }
        all
    }

    #[test]
    fn every_packet_goes_there_and_back() {
        for version in [Version::V3, Version::V5] {
            samples(version).iter().for_each(|p| there_and_back(p, version));
        }
    }

    #[test]
    fn broken_bytes_never_panic() {
        use rand::{Rng, SeedableRng};
        let mut random = rand::rngs::StdRng::seed_from_u64(7);
        for version in [Version::V3, Version::V5] {
            for packet in samples(version) {
                let mut good = BytesMut::new();
                encode(&packet, version, &mut good);
                for _ in 0..3000 {
                    let mut b = good.clone();
                    for _ in 0..random.gen_range(1..4) {
                        let at = random.gen_range(0..b.len());
                        b[at] = random.gen();
                    }
                    let _ = decode(&mut b, version, 1 << 16);
                }
            }
        }
    }

    #[test]
    fn wrong_packets_are_refused() {
        let why = |bytes: &[u8]| decode(&mut BytesMut::from(bytes), Version::V5, 100).unwrap_err().0;
        assert_eq!(why(&[0x36, 2, 0, 0]), Reason::MALFORMED, "QoS 3");
        assert_eq!(why(&[0x30, 4, 0, 1, b'#', 0]), Reason::BAD_TOPIC, "a wildcard in a topic");
        assert_eq!(why(&[0x30, 3, 0, 0, 0]), Reason::BAD_TOPIC, "no topic and no alias");
        assert_eq!(why(&[0x30, 0xFF, 0xFF, 0x03]), Reason::PACKET_TOO_LARGE, "refused before it is there");
        assert_eq!(why(&[0x30, 0xFF, 0xFF, 0xFF, 0xFF]), Reason::MALFORMED);
        assert_eq!(why(&[0x80, 0]), Reason::MALFORMED, "wrong flags");
        assert_eq!(why(&[0x82, 3, 0, 1, 0]), Reason::PROTOCOL_ERROR, "nothing to subscribe to");
        assert_eq!(why(&[0xE0, 2, 0, 0x40]), Reason::MALFORMED);
        assert_eq!(why(&[0x10, 7, 0, 4, b'M', b'Q', b'T', b'T', 3]), Reason::UNSUPPORTED_VERSION);
    }
}
