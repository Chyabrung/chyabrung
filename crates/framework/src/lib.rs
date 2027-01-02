//! # <img src="https://github.com/Chyabrung/chyabrung/raw/main/docs/assets/favicon.svg?sanitize=true" alt="" width="32"> Chyabrung — build with rhythm
//!
//! A fullstack web framework for Rust: a fast Tokio/Hyper HTTP core, an
//! expressive ORM, authentication, HTML views with Rust scripts, background
//! jobs, mail and file storage — in one crate with one prelude.
//!
//! ```no_run
//! use chyabrung::prelude::*;
//!
//! async fn home() -> &'static str { "Hello from Chyabrung" }
//!
//! #[tokio::main]
//! async fn main() {
//!     App::new()
//!         .middleware(logger())
//!         .routes(|route| {
//!             route.get("/", home);
//!             route.prefix("/api").group(|route| {
//!                 route.get("/ping", || async { "pong" });
//!             });
//!         })
//!         .listen("0.0.0.0:2007")
//!         .await;
//! }
//! ```
//!
//! ## Cargo features
//!
//! | feature    | enables                                                  |
//! |------------|----------------------------------------------------------|
//! | `macros`   | `#[controller]`, `#[model]`, `#[policy]`, `#[derive(Validate / ToSchema)]` (default) |
//! | `sqlite` / `postgres` / `mysql` | the [`db`] module with that driver   |
//! | `redis`    | Redis cache (and Redis job queue with `jobs`)            |
//! | `auth`     | [`auth`]: sessions, JWT, Argon2, guards, policies, CSRF, OAuth     |
//! | `jobs` / `jobs-db` | [`jobs`]: background queues                      |
//! | `mail`     | [`mail`]: SMTP with templates                            |
//! | `notifications` | [`notification`]: telling users something, by email, on the site and more |
//! | `storage`  | [`storage`]: local, S3 and R2 file storage               |
//! | `http-client` | [`http::client`]: requests to other services and APIs    |
//! | `images`   | `{{ image("/assets/cat.jpg", alt="A cat") }}` in views: pictures in several sizes |
//! | `graphql`  | [`graphql`]: a GraphQL API                               |
//! | `tenancy`  | [`tenancy`]: subdomain multi-tenancy                     |
//! | `services` | [`service`]: messages between services                   |
//! | `mqtt`     | [`mqtt`]: devices over MQTT, with a client and a broker     |
//! | `nats` / `mqtt` / `rabbitmq` / `kafka` / `grpc` | those messages over NATS, MQTT, RabbitMQ, Kafka or gRPC |
//! | `full`     | everything but the row above                             |

#![warn(missing_docs)]
#![forbid(unsafe_code)]

pub use chyabrung_core::*;
pub use chyabrung_core::reexports::{bytes, futures_util, hyper, tokio, tracing};
pub use serde;
pub use serde_json;

#[cfg(feature = "macros")]
pub use chyabrung_macros::{controller, controllers};
#[cfg(feature = "macros")]
pub use chyabrung_macros::live;
#[cfg(feature = "macros")]
pub use chyabrung_macros::test;

/// Background tasks that keep the request's context (its app, database,
/// cache and test clock): `chyabrung::task::spawn(async { ... })`.
pub mod task {
    pub use chyabrung_core::task::Context;
    /// Wait for several futures at once, stopping at the first error:
    /// `let (a, b) = task::try_join!(client::get(url1), client::get(url2))?;`
    pub use tokio::try_join;
    /// Wait for several futures at once: `let (a, b) = task::join!(one, two);`
    pub use tokio::join;
    #[cfg(not(feature = "db"))]
    pub use chyabrung_core::task::spawn;
    #[cfg(feature = "db")]
    pub use chyabrung_db::task::spawn;
}

/// Streams: `use chyabrung::stream::{self, StreamExt, TryStreamExt};`
pub use futures_util::stream;

/// HTTP types (`StatusCode`, `Method`, `HeaderMap`...) and, with the
/// `http-client` feature, the client for requests to other services.
pub mod http {
    pub use ::http::*;
    #[cfg(feature = "http-client")]
    pub use chyabrung_core::client;
}

#[doc(hidden)]
pub mod __private {
    pub async fn test_scope<F: std::future::Future>(fut: F) -> F::Output {
        #[cfg(feature = "db")]
        let fut = async move { chyabrung_db::CacheStore::memory().scope(fut).await };
        chyabrung_core::test_run::scope(fut).await
    }
}

#[cfg(feature = "graphql")]
pub mod graphql;
#[cfg(feature = "db")]
pub mod idempotency;
pub mod live;
pub mod rate_limit;
pub mod validation;

/// Maintenance mode: `chy down` / `chy up`.
pub use chyabrung_core::maintenance;

/// OpenAPI: the generated spec, Swagger UI and the `ToSchema` trait (and derive).
pub mod openapi {
    pub use chyabrung_core::openapi::*;
    #[cfg(feature = "macros")]
    pub use chyabrung_macros::ToSchema;
}

/// Plugins: `App::new().plugin(Reports::new())`.
pub mod plugin {
    pub use chyabrung_core::plugin::*;
    #[cfg(feature = "macros")]
    pub use chyabrung_macros::plugin_views as views;
}

/// Database: query builder, models, migrations, seeders and cache.
#[cfg(feature = "db")]
pub mod db {
    pub use chyabrung_db::*;
    #[cfg(feature = "macros")]
    pub use chyabrung_macros::{migrations, model};
}

/// Authentication and security.
#[cfg(feature = "auth")]
pub mod auth {
    pub use chyabrung_auth::*;
    #[cfg(feature = "macros")]
    pub use chyabrung_macros::policy;
}

/// WebSockets: `async fn chat(ws: WebSocketUpgrade) -> Response`.
pub mod ws {
    pub use chyabrung_ws::*;
}

/// Background jobs.
#[cfg(feature = "jobs")]
pub mod jobs {
    pub use chyabrung_jobs::*;
}

/// Sending mail.
#[cfg(feature = "mail")]
pub mod mail {
    pub use chyabrung_mail::*;
}

/// Notifications: `user.notify(OrderShipped { .. }).await?`.
#[cfg(feature = "notifications")]
pub mod notification {
    pub use chyabrung_notifications::*;
}

/// Devices over MQTT: a client, a broker and handlers for topics. See [`mqtt::Mqtt`].
#[cfg(feature = "mqtt")]
pub use chyabrung_mqtt as mqtt;

/// Messages between services: `service::ask(...)` and `service::emit(...)`.
#[cfg(feature = "services")]
pub mod service {
    #[cfg(feature = "grpc")]
    pub use chyabrung_grpc::Grpc;
    pub use chyabrung_services::*;
}

/// File storage: `storage::put("reports/may.csv", data).await?`.
#[cfg(feature = "storage")]
pub mod storage {
    pub use chyabrung_storage::*;
}

pub mod schedule;

/// API resources: how models look as JSON (`#[resource(Model)]`, `JsonResource`).
pub mod resource;

#[cfg(feature = "tenancy")]
pub mod tenancy;

#[cfg(all(feature = "auth", feature = "db"))]
pub mod two_factor;

/// Everything for typical apps: `use chyabrung::prelude::*;`
pub mod prelude {
    pub use chyabrung_core::prelude::*;
    pub use chyabrung_core::{Error, Result};
    pub use chyabrung_ws::{WebSocket, WebSocketUpgrade};

    #[cfg(feature = "macros")]
    pub use chyabrung_macros::{controller, controllers, resource, ToSchema, Validate};

    #[cfg(feature = "db")]
    pub use chyabrung_db::{
        Cache, CacheStore, Db, Factory, Faker, LoadRelations, Migrator, Model, ModelHooks, ModelQuery, Page, QueryBuilder, Schema, Seeder,
        Value,
    };
    #[cfg(all(feature = "db", feature = "macros"))]
    pub use chyabrung_macros::model;

    #[cfg(feature = "auth")]
    pub use chyabrung_auth::{
        authenticate, csrf, password, require_auth, require_login, require_permission, require_role, sessions, Access, Auth, Authorizable, AuthorizeVisitor, CsrfToken,
        Identity, Jwt, Key, Roles, Session,
    };

    #[cfg(all(feature = "auth", feature = "macros"))]
    pub use chyabrung_macros::policy;

    #[cfg(all(feature = "auth", feature = "db"))]
    pub use crate::two_factor::TwoFactor;
    #[cfg(all(feature = "auth", feature = "db"))]
    pub use chyabrung_auth::{database_sessions, ApiToken, TokenPair, Tokens};
    #[cfg(feature = "passkeys")]
    pub use chyabrung_auth::Passkey;

    #[cfg(feature = "jobs")]
    pub use chyabrung_jobs::{Job, JobContext, Queue, Worker};

    #[cfg(feature = "mail")]
    pub use chyabrung_mail::{Attachment, Mail, Mailable, Mailer, MailMessage};

    #[cfg(feature = "notifications")]
    pub use crate::notification::{self, Channel, Notifiable, Notification};

    #[cfg(feature = "storage")]
    pub use crate::storage::{self, StorageApp, StoreUpload};

    #[cfg(feature = "mqtt")]
    pub use crate::mqtt::{self, Mqtt, MqttApp, Topics};
    #[cfg(feature = "services")]
    pub use crate::service::{self, Messages, Service, ServiceApp};

    #[cfg(feature = "tenancy")]
    pub use crate::tenancy::{tenancy, Tenant};
    #[cfg(all(feature = "tenancy", feature = "auth"))]
    pub use crate::tenancy::tenant_guard;

    #[cfg(feature = "graphql")]
    pub use crate::graphql::{self, GraphQL, GraphQLRoute};
    #[cfg(feature = "db")]
    pub use crate::idempotency::idempotency;
    pub use crate::live;
    pub use crate::rate_limit::{self, Limit, Throttle};
    pub use crate::resource::{merge, merge_when, when, JsonResource, JsonValue, Resource, ResourceCollection};
    pub use crate::schedule::{Schedule, ScheduleApp, Weekday};
    pub use async_trait::async_trait;
    pub use chyabrung_core::reexports::tracing;
    pub use serde::{Deserialize, Serialize};
    pub use serde_json::json;
}
