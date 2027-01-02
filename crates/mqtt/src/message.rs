//! Messages and what can be sent in them.

use crate::packet::{Properties, QoS};
use bytes::Bytes;
use chyabrung_core::extract::FromRequestParts;
use chyabrung_core::{Error, Json, Result};
use http::request::Parts;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::sync::Arc;
use tokio::sync::mpsc;

/// A message that arrived.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Message {
    /// Where it was sent to, such as `home/kitchen/temperature`.
    pub topic: String,
    /// What was sent.
    pub data: Bytes,
    /// How it was delivered.
    pub qos: QoS,
    /// Whether the server had kept it: it is the latest one, perhaps an old one.
    pub retained: bool,
    /// Whether the server sends it again, because it was not confirmed.
    pub again: bool,
    /// The extra values of MQTT 5.
    pub properties: Properties,
}

/// Confirms a message to the server when it is dropped, from
/// [`Messages::next_with_receipt`](crate::Messages::next_with_receipt).
#[derive(Debug)]
#[must_use = "keep it until the message is handled"]
pub struct Receipt {
    _done: Option<Arc<Done>>,
}

/// A message, and what confirms it once all subscriptions that got it are done.
pub(crate) struct Delivery {
    pub message: Message,
    pub done: Option<Arc<Done>>,
}

impl Delivery {
    pub(crate) fn split(self) -> (Message, Receipt) {
        (self.message, Receipt { _done: self.done })
    }
}

/// Tells the connection that a message was handled.
#[derive(Debug)]
pub(crate) struct Done {
    pub id: u16,
    pub connection: u64,
    pub tell: mpsc::UnboundedSender<(u64, u16)>,
}

impl Drop for Done {
    fn drop(&mut self) {
        let _ = self.tell.send((self.connection, self.id));
    }
}

impl Message {
    /// A message for a test.
    pub fn new(topic: impl Into<String>, data: impl IntoPayload) -> Result<Self> {
        let Payload { data, content_type } = data.into_payload()?;
        let properties = Properties { content_type, ..Default::default() };
        Ok(Self { topic: topic.into(), data, qos: QoS::AtMostOnce, retained: false, again: false, properties })
    }

    /// Its text. Fails when it is not UTF-8.
    pub fn text(&self) -> Result<&str> {
        std::str::from_utf8(&self.data).map_err(|_| Error::bad_request(format!("the message on `{}` is not text", self.topic)))
    }

    /// Its JSON as a value.
    pub fn json<T: DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_slice(&self.data).map_err(|e| Error::bad_request(format!("the message on `{}` can't be read: {e}", self.topic)))
    }

    /// An extra value that the sender added (a user property).
    pub fn property(&self, name: &str) -> Option<&str> {
        self.properties.user.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// As JSON for pages: `{ "topic": .., "data": .. }`. Data that is not
    /// JSON becomes text.
    pub fn to_value(&self) -> serde_json::Value {
        let data: serde_json::Value = serde_json::from_slice(&self.data).unwrap_or_else(|_| String::from_utf8_lossy(&self.data).into());
        serde_json::json!({ "topic": self.topic, "data": data })
    }
}

impl FromRequestParts for Message {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        let message = parts.extensions.get::<Message>().cloned();
        message.ok_or_else(|| Error::internal("`mqtt::Message` works only in handlers for topics: `mqtt.on(\"home/#\", handler)`"))
    }
}

/// The bytes of a message and what they are.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct Payload {
    /// The bytes.
    pub data: Bytes,
    /// Their type, such as `application/json`.
    pub content_type: Option<String>,
}

/// What can be sent: text, numbers, `true`, bytes, and JSON with
/// `data! { .. }`, `json!(..)` or `Json(value)`.
pub trait IntoPayload {
    /// Make the bytes.
    fn into_payload(self) -> Result<Payload>;
}

fn plain(data: impl Into<Bytes>) -> Result<Payload> {
    Ok(Payload { data: data.into(), content_type: None })
}

fn json(value: &impl Serialize) -> Result<Payload> {
    Ok(Payload { data: serde_json::to_vec(value)?.into(), content_type: Some("application/json".into()) })
}

impl IntoPayload for Payload {
    fn into_payload(self) -> Result<Payload> {
        Ok(self)
    }
}

macro_rules! bytes {
    ($($kind:ty),*) => {$(
        impl IntoPayload for $kind {
            fn into_payload(self) -> Result<Payload> {
                plain(self)
            }
        }
    )*};
}
bytes!(String, Vec<u8>, Bytes);

macro_rules! text {
    ($($kind:ty),*) => {$(
        impl IntoPayload for $kind {
            fn into_payload(self) -> Result<Payload> {
                plain(self.to_string())
            }
        }
    )*};
}
text!(&str, &String, bool, i8, i16, i32, i64, u8, u16, u32, u64, usize, f32, f64);

impl IntoPayload for &[u8] {
    fn into_payload(self) -> Result<Payload> {
        plain(self.to_vec())
    }
}

impl<const N: usize> IntoPayload for &[u8; N] {
    fn into_payload(self) -> Result<Payload> {
        plain(self.to_vec())
    }
}

impl<T: Serialize> IntoPayload for Json<T> {
    fn into_payload(self) -> Result<Payload> {
        json(&self.0)
    }
}

impl IntoPayload for serde_json::Value {
    fn into_payload(self) -> Result<Payload> {
        json(&self)
    }
}

impl IntoPayload for chyabrung_core::view::Data {
    fn into_payload(self) -> Result<Payload> {
        json(&self)
    }
}
