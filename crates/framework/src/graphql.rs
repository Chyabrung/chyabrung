//! GraphQL: clients ask for exactly the fields they need, on one route.
//!
//! ```
//! use chyabrung::prelude::*;
//!
//! struct Query;
//!
//! #[graphql::object]
//! impl Query {
//!     async fn hello(&self, name: String) -> String {
//!         format!("Hello {name}")
//!     }
//! }
//!
//! fn routes(route: &mut Route) {
//!     route.graphql("/graphql", GraphQL::new(Query));
//! }
//! ```
//!
//! `#[model(graphql)]` makes a model a GraphQL type, with its relations. In
//! development, open the route in a browser to try queries.

pub use chyabrung_graphql::*;
#[cfg(feature = "macros")]
pub use chyabrung_macros::{
    graphql_choices as choices, graphql_fields as fields, graphql_input as input, graphql_object as object,
    graphql_subscription as subscription,
};
pub use lib::{Context, MaybeUndefined, MergedObject, MergedSubscription, ID};

use crate::futures_util::future::BoxFuture;
use chyabrung_core::{Result, Validate};

/// Finds out whether an argument has `#[validate]` rules.
#[doc(hidden)]
pub struct Check<'a, T>(pub &'a T);

#[doc(hidden)]
pub struct Rules;
#[doc(hidden)]
pub struct NoRules;

#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "a method whose input has `#[validate]` rules must return `Result<...>`",
    label = "the input can be wrong, so this can fail"
)]
pub trait MayIgnoreErrors {}
impl MayIgnoreErrors for NoRules {}

#[doc(hidden)]
pub fn needs_result<T: MayIgnoreErrors>(_: T) {}

#[doc(hidden)]
pub trait CheckRules {
    fn check(&self) -> BoxFuture<'static, Result<()>>;
    fn rules(&self) -> Rules {
        Rules
    }
}

impl<T: Validate> CheckRules for Check<'_, T> {
    fn check(&self) -> BoxFuture<'static, Result<()>> {
        Box::pin(crate::validation::check(self.0))
    }
}

#[doc(hidden)]
pub trait NoCheck {
    fn check(&self) -> std::future::Ready<Result<()>> {
        std::future::ready(Ok(()))
    }
    fn rules(&self) -> NoRules {
        NoRules
    }
}

impl<T> NoCheck for &Check<'_, T> {}
