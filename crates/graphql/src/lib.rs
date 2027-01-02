//! # chyabrung-graphql
//!
//! A GraphQL API on one route. Apps use it as `chyabrung::graphql`, which adds
//! the macros such as `#[graphql::object]`:
//!
//! ```ignore
//! route.graphql("/graphql", GraphQL::new(Query));
//! ```

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod api;
#[cfg(feature = "db")]
mod relations;

pub use api::*;
#[cfg(feature = "db")]
#[doc(hidden)]
pub use relations::{relation, Loaded};

/// A model with `#[model(graphql(fields))]`.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not show these fields yet",
    label = "write `#[model(graphql(fields))]` on `{Self}`"
)]
pub trait HasFields {}
