//! MQTT 3.1.1 and 5 for the Chyabrung web framework: a client, a broker, and
//! handlers for the messages of devices.
//!
//! In an app, name the topics and what to do with them:
//!
//! ```no_run
//! use chyabrung_core::prelude::*;
//! use chyabrung_mqtt::{Mqtt, MqttApp, Topics};
//!
//! fn topics(mqtt: &mut Topics) {
//!     mqtt.on("home/{room}/temperature", measured);
//! }
//!
//! async fn measured(Path(room): Path<String>, Json(degrees): Json<f64>) {
//!     println!("{room}: {degrees} °C");
//! }
//!
//! # async fn run() {
//! App::new().mqtt(Mqtt::new(topics)).serve().await;
//! # }
//! ```
//!
//! The broker is the one in `MQTT_URL`, or one in the same program:
//!
//! ```no_run
//! # use chyabrung_mqtt::{Account, Broker, Mqtt};
//! # async fn run() -> chyabrung_core::Result<()> {
//! let broker = Broker::new()
//!     .listen("0.0.0.0:1883")
//!     .account(Account::new("sensor").password("secret").publish("home/#"))
//!     .start()
//!     .await?;
//! let mqtt = Mqtt::new(|_| {}).broker(&broker);
//! # Ok(()) }
//! ```
//!
//! Without an app, [`Client`] connects to every MQTT server:
//!
//! ```no_run
//! # use chyabrung_mqtt::Client;
//! # async fn run() -> chyabrung_core::Result<()> {
//! let client = Client::connect("mqtt://127.0.0.1:1883").await?;
//! client.publish("home/lamp", "on").await?;
//! let mut messages = client.subscribe("home/+/temperature").await?;
//! while let Some(message) = messages.next().await {
//!     println!("{}: {}", message.topic, message.text()?);
//! }
//! # Ok(()) }
//! ```

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod app;
mod broker;
mod client;
mod login;
mod message;
mod net;
mod packet;
mod topic;
mod url;

pub use client::{Ask, Client, ClientCredentials, LastWill, Messages, Options, PublishMessage, Sent, Server, Subscribe};
pub use login::{ClientLogin, ClientMethod, Scram, ServerLogin, ServerMethod, Step};
pub use message::{IntoPayload, Message, Payload, Receipt};
pub use net::{Certificate, Tls};
pub use packet::{Properties, QoS, Reason, RetainHandling, Version};
pub use topic::{covers, is_filter, is_topic, Topic};
#[cfg(feature = "auth")]
pub use broker::JwtLogin;
pub use broker::{Account, Action, Audit, Bridge, Broker, Cluster, ConnectedClient, Login, OAuthLogin, Password, RunningBroker, Stats, Visitor};
pub use app::{ask, client, publish, socket, sse, sse_with, subscribe, websocket, Mqtt, MqttApp, TopicOptions, Topics};
