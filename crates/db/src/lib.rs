//! # chyabrung-db
//!
//! Database layer for Chyabrung on SQLx's native PostgreSQL, MySQL and
//! SQLite drivers. The same code runs on all three, with full column-type support:
//!
//! - [`Db`]: pooled connections, raw queries and transactions
//! - [`QueryBuilder`]: expressive fluent queries
//! - [`Model`]: typed models with relations, eager loading, scopes, hooks and mass-assignment rules
//! - [`Schema`] + [`Migrator`]: migrations with up/down (Rust or SQL files)
//! - [`Seeder`], [`Factory`], [`Faker`]: test and demo data
//! - [`search`]: full-text search on each database's own engine (`Post::on(&db).search("drum")`)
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
pub mod relation;
pub mod schema;
pub mod search;
pub mod seed;
pub mod timestamp;
pub mod value;
pub mod web;

pub use cache::{Cache, CacheStore, MemoryStore};
pub use db::{db_err, Db, DbOptions, Tx};
pub use dialect::Dialect;
pub use migrate::{MigrationStatus, Migrator};
pub use model::{Model, ModelHooks, ModelQuery};
pub use relation::{RelationDef, RelationKind};
pub use query::{Page, QueryBuilder, Sql};
pub use schema::{Blueprint, ColumnDef, Schema};
pub use seed::{run_seeders, Factory, FactoryBuilder, Faker, Seeder};
pub use timestamp::Timestamp;
pub use value::Value;

#[cfg(feature = "redis")]
pub use cache::RedisStore;

/// Re-exported for derive macros and advanced use.
pub use async_trait::async_trait;
pub use sqlx;
