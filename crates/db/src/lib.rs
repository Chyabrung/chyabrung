//! # chyabrung-db
//!
//! Database layer for Chyabrung, built on SQLx's `Any` driver so the same
//! code runs on PostgreSQL, MySQL and SQLite:
//!
//! - [`Db`]: pooled connections, raw queries and transactions
//! - [`QueryBuilder`]: Laravel/Eloquent-style fluent queries
//! - [`Model`]: typed models with `has_many` / `has_one` / `belongs_to`
//! - [`Schema`] + [`Migrator`]: migrations with up/down (Rust or SQL files)
//! - [`Seeder`], [`Factory`], [`Faker`]: test and demo data
//! - [`Cache`]: memory or Redis with `get` / `set` / `remember`
//!
//! Enable drivers with the `sqlite` (default), `postgres` and `mysql` features.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

pub mod cache;
pub mod db;
pub mod de;
pub mod dialect;
pub mod migrate;
pub mod model;
pub mod query;
pub mod schema;
pub mod seed;
pub mod value;

pub use cache::{Cache, CacheStore, MemoryStore};
pub use db::{db_err, Db, DbOptions, Tx};
pub use dialect::Dialect;
pub use migrate::{Migration, MigrationStatus, Migrator};
pub use model::{Model, ModelQuery};
pub use query::{Page, QueryBuilder, Sql};
pub use schema::{Blueprint, ColumnDef, Schema};
pub use seed::{run_seeders, Factory, FactoryBuilder, Faker, Seeder};
pub use value::Value;

#[cfg(feature = "redis")]
pub use cache::RedisStore;

/// Re-exported for derive macros and advanced use.
pub use async_trait::async_trait;
pub use sqlx;
