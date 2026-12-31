//! # chyabrung-services
//!
//! Messages between services: ask another service something and wait for the
//! answer, or tell all of them that something happened.
//!
//! ```
//! use chyabrung_core::prelude::*;
//! use chyabrung_services::{self as service, Messages, Service, ServiceApp};
//!
//! fn messages(messages: &mut Messages) {
//!     messages.answer("orders.total", total);
//!     messages.on("orders.paid", pack);
//! }
//!
//! async fn total() -> Json<i64> { Json(12) }
//! async fn pack() {}
//!
//! async fn pay() -> Result<String> {
//!     let total: i64 = service::ask("orders.total", data! { order: 7 }).await?;
//!     service::emit("orders.paid", data! { order: 7 }).await?;
//!     Ok(format!("Paid {total}"))
//! }
//!
//! let app = App::new().service(Service::new("orders", messages));
//! ```
//!
//! `MESSAGES_URL` says where messages travel:
//!
//! | `MESSAGES_URL` | feature |
//! |---|---|
//! | not set: they stay inside the app | |
//! | `redis://127.0.0.1:6379` | `redis` |
//! | `nats://127.0.0.1:4222` | `nats` |
//! | `mqtt://127.0.0.1:1883` | `mqtt` |
//! | `amqp://guest:guest@127.0.0.1:5672` | `rabbitmq` |
//! | `kafka://127.0.0.1:9092` | `kafka` |
//!
//! gRPC connects two services directly, see `Grpc` (feature `grpc`). For
//! anything else, write a [`Transport`].

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod client;
mod fake;
#[cfg(feature = "grpc")]
mod grpc;
mod inbox;
#[cfg(feature = "kafka")]
mod kafka;
mod memory;
mod message;
#[cfg(feature = "mqtt")]
mod mqtt;
#[cfg(feature = "nats")]
mod nats;
#[cfg(feature = "rabbitmq")]
mod rabbitmq;
#[cfg(feature = "redis")]
mod redis;
mod service;
mod transport;
mod url;

pub use client::{ask, emit, Ask, Emit};
pub use fake::{fake, Fake};
#[cfg(feature = "grpc")]
pub use grpc::Grpc;
pub use inbox::Inbox;
pub use message::{Message, Reply};
pub use service::{Failed, MessageGroup, MessageOptions, Messages, Service, ServiceApp};
pub use transport::Transport;
