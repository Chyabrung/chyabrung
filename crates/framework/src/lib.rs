//! # Chyabrung 🥁 — build with rhythm
//!
//! A fullstack web framework for Rust: a fast Tokio/Hyper HTTP core, an
//! expressive ORM, authentication, a Leptos-powered frontend, background
//! jobs, mail and file storage — in one crate with one prelude.
//!
//! ```no_run
//! use chyabrung::prelude::*;
//!
//! async fn home() -> &'static str { "Hello from Chyabrung 🥁" }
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
//! | `macros`   | `#[controller]`, `#[model]`, `#[derive(Validate / ToSchema)]` (default) |
//! | `sqlite` / `postgres` / `mysql` | the [`db`] module with that driver   |
//! | `redis`    | Redis cache (and Redis job queue with `jobs`)            |
//! | `auth`     | [`auth`]: sessions, JWT, Argon2, guards, CSRF, OAuth     |
//! | `ui`       | [`ui`]: Leptos SSR, file-based routing, server functions |
//! | `jobs` / `jobs-db` | [`jobs`]: queues and the cron scheduler          |
//! | `mail`     | [`mail`]: SMTP with templates                            |
//! | `storage`  | [`storage`]: local, S3 and R2 file storage               |
//! | `tenancy`  | [`tenancy`]: subdomain multi-tenancy                     |
//! | `full`     | everything                                               |

#![warn(missing_docs)]
#![forbid(unsafe_code)]

#[cfg(not(target_arch = "wasm32"))]
pub use chyabrung_core::*;
#[cfg(not(target_arch = "wasm32"))]
pub use chyabrung_core::reexports::{bytes, futures_util, hyper, tokio, tracing};
#[cfg(not(target_arch = "wasm32"))]
pub use http;
pub use serde;
pub use serde_json;

#[cfg(all(feature = "macros", not(target_arch = "wasm32")))]
pub use chyabrung_macros::controller;
#[cfg(all(feature = "macros", not(target_arch = "wasm32")))]
pub use chyabrung_macros::test;

/// Background tasks that keep the request's context (its app, database,
/// cache and test clock): `chyabrung::task::spawn(async { ... })`.
#[cfg(not(target_arch = "wasm32"))]
pub mod task {
    pub use chyabrung_core::task::Context;
    #[cfg(not(feature = "db"))]
    pub use chyabrung_core::task::spawn;
    #[cfg(feature = "db")]
    pub use chyabrung_db::task::spawn;
}

#[doc(hidden)]
#[cfg(not(target_arch = "wasm32"))]
pub mod __private {
    pub async fn test_scope<F: std::future::Future>(fut: F) -> F::Output {
        #[cfg(feature = "db")]
        let fut = async move { chyabrung_db::CacheStore::memory().scope(fut).await };
        chyabrung_core::clock::with_test_clock(fut).await
    }
}

/// Validation: the `Validate` trait, rules and (with `macros`) the derive.
#[cfg(not(target_arch = "wasm32"))]
pub mod validation {
    pub use chyabrung_core::validation::*;
    #[cfg(feature = "macros")]
    pub use chyabrung_macros::Validate;
}

/// Maintenance mode: `chy down` / `chy up`.
#[cfg(not(target_arch = "wasm32"))]
pub use chyabrung_core::maintenance;

/// OpenAPI: the generated spec, Swagger UI and the `ToSchema` trait (and derive).
#[cfg(not(target_arch = "wasm32"))]
pub mod openapi {
    pub use chyabrung_core::openapi::*;
    #[cfg(feature = "macros")]
    pub use chyabrung_macros::ToSchema;
}

/// Database: query builder, models, migrations, seeders and cache.
#[cfg(all(feature = "db", not(target_arch = "wasm32")))]
pub mod db {
    pub use chyabrung_db::*;
    #[cfg(feature = "macros")]
    pub use chyabrung_macros::{migrations, model};
}

/// Authentication and security.
#[cfg(all(feature = "auth", not(target_arch = "wasm32")))]
pub mod auth {
    pub use chyabrung_auth::*;
}

/// The frontend: SSR pages, islands, server functions, SSG and Tailwind.
#[cfg(feature = "ui")]
pub mod ui {
    pub use chyabrung_macros::{file_routes, server};
    pub use chyabrung_ui::*;
}

/// Background jobs and the scheduler.
#[cfg(all(feature = "jobs", not(target_arch = "wasm32")))]
pub mod jobs {
    pub use chyabrung_jobs::*;
}

/// Sending mail.
#[cfg(all(feature = "mail", not(target_arch = "wasm32")))]
pub mod mail {
    pub use chyabrung_mail::*;
}

/// File storage.
#[cfg(all(feature = "storage", not(target_arch = "wasm32")))]
pub mod storage {
    pub use chyabrung_storage::*;
}

/// API resources: how models look as JSON (`#[resource(Model)]`, `JsonResource`).
#[cfg(not(target_arch = "wasm32"))]
pub mod resource;

#[cfg(all(feature = "tenancy", not(target_arch = "wasm32")))]
pub mod tenancy;

/// Everything for typical apps: `use chyabrung::prelude::*;`
#[cfg(not(target_arch = "wasm32"))]
pub mod prelude {
    pub use chyabrung_core::prelude::*;
    pub use chyabrung_core::{Error, Result};

    #[cfg(feature = "macros")]
    pub use chyabrung_macros::{controller, resource, ToSchema, Validate};

    #[cfg(feature = "db")]
    pub use chyabrung_db::{
        Cache, CacheStore, Db, Factory, Faker, Migrator, Model, ModelHooks, ModelQuery, Page, QueryBuilder, Schema, Seeder,
        Timestamp, Value,
    };
    #[cfg(all(feature = "db", feature = "macros"))]
    pub use chyabrung_macros::model;

    #[cfg(feature = "auth")]
    pub use chyabrung_auth::{
        authenticate, csrf, password, require_auth, require_permission, require_role, sessions, Auth, CsrfToken,
        Identity, Jwt, Key, Roles, Session,
    };

    #[cfg(feature = "ui")]
    pub use chyabrung_macros::server;
    #[cfg(feature = "ui")]
    pub use chyabrung_ui::{AppUiExt, Document, PageContext, Pages, ServerFnError};

    #[cfg(feature = "jobs")]
    pub use chyabrung_jobs::{Job, JobContext, Queue, Scheduler, Worker};

    #[cfg(feature = "mail")]
    pub use chyabrung_mail::{Attachment, Mail, Mailable, Mailer, MailMessage};

    #[cfg(feature = "storage")]
    pub use chyabrung_storage::Storage;

    #[cfg(feature = "tenancy")]
    pub use crate::tenancy::{tenancy, Tenant};
    #[cfg(all(feature = "tenancy", feature = "auth"))]
    pub use crate::tenancy::tenant_guard;

    pub use crate::resource::{merge, merge_when, when, JsonResource, JsonValue, Resource, ResourceCollection};
    pub use async_trait::async_trait;
    pub use chyabrung_core::reexports::tracing;
    pub use serde::{Deserialize, Serialize};
    pub use serde_json::json;
}

/// The browser-side prelude (wasm32): shared types and server function stubs.
#[cfg(target_arch = "wasm32")]
pub mod prelude {
    pub use serde::{Deserialize, Serialize};
    pub use serde_json::json;
    #[cfg(feature = "ui")]
    pub use chyabrung_macros::server;
    #[cfg(feature = "ui")]
    pub use chyabrung_ui::ServerFnError;
}
