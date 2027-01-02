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
//! - [`Cache`]: `put` / `get` / `remember` / locks on memory, files, the database, Redis or Memcached
//!
//! Enable drivers with the `postgres` (default), `mysql` and `sqlite` features.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

pub mod cache;
pub mod db;
pub mod de;
pub mod dialect;
#[cfg(any(feature = "postgres", feature = "redis"))]
#[doc(hidden)]
pub mod live;
pub mod migrate;
#[cfg(feature = "postgres")]
mod pg_types;
pub mod model;
pub mod query;
pub mod relation;
pub mod schema;
pub mod search;
pub mod task;
pub mod seed;
mod tenant;
pub mod value;
pub mod web;

pub use cache::{Cache, CacheConfig, CacheDriver, CacheStore, DatabaseStore, Lock, LockTimeout, StoreConfig};
pub use db::{db_err, Db, DbOptions, Tx};
pub use dialect::Dialect;
pub use migrate::{MigrationStatus, Migrator};
pub use model::{Model, ModelHooks, ModelQuery};
pub use relation::{LoadRelations, RelationDef, RelationKind};
pub use query::{Page, QueryBuilder, Sql};
pub use schema::{Blueprint, ColumnDef, Schema};
pub use seed::{run_seeders, Factory, FactoryBuilder, Faker, Seeder};
pub use value::Value;


/// Re-exported for derive macros and advanced use.
pub use async_trait::async_trait;
pub use sqlx;
