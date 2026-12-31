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

pub use chyabrung_core::graphql::*;
#[cfg(feature = "macros")]
pub use chyabrung_macros::{
    graphql_choices as choices, graphql_fields as fields, graphql_input as input, graphql_object as object,
    graphql_subscription as subscription,
};
pub use lib::{Context, MaybeUndefined, MergedObject, MergedSubscription, ID};

use crate::futures_util::future::BoxFuture;
use chyabrung_core::{Result, Validate};

/// A model with `#[model(graphql(fields))]`.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not show these fields yet",
    label = "write `#[model(graphql(fields))]` on `{Self}`"
)]
pub trait HasFields {}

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

#[cfg(feature = "db")]
pub use relations::{relation, Loaded};

#[cfg(feature = "db")]
mod relations {
    use super::lib::dataloader::{DataLoader, Loader};
    use chyabrung_core::{Error, Result};
    use chyabrung_db::{Db, Model};
    use std::collections::HashMap;
    use std::hash::{Hash, Hasher};
    use std::sync::Arc;

    /// Whether a relation field was filled by `with` or `load`.
    #[doc(hidden)]
    pub trait Loaded: Default {
        fn is_loaded(&self) -> bool;
    }
    impl<T> Loaded for Option<T> {
        fn is_loaded(&self) -> bool {
            self.is_some()
        }
    }
    impl<T> Loaded for Vec<T> {
        fn is_loaded(&self) -> bool {
            !self.is_empty()
        }
    }

    /// A row waiting for its relation. Rows with the same key are loaded once.
    #[derive(Clone)]
    struct Waiting<M> {
        key: String,
        row: M,
    }
    impl<M> PartialEq for Waiting<M> {
        fn eq(&self, other: &Self) -> bool {
            self.key == other.key
        }
    }
    impl<M> Eq for Waiting<M> {}
    impl<M> Hash for Waiting<M> {
        fn hash<H: Hasher>(&self, state: &mut H) {
            self.key.hash(state);
        }
    }

    struct Relation(&'static str);

    impl<M: Model + Clone> Loader<Waiting<M>> for Relation {
        type Value = M;
        type Error = Arc<Error>;

        async fn load(&self, keys: &[Waiting<M>]) -> std::result::Result<HashMap<Waiting<M>, M>, Arc<Error>> {
            let mut rows: Vec<M> = keys.iter().map(|k| k.row.clone()).collect();
            let db = Db::current().map_err(Arc::new)?;
            chyabrung_db::relation::load_all(&db, &mut rows, &[self.0.to_string()]).await.map_err(Arc::new)?;
            Ok(keys.iter().cloned().zip(rows).collect())
        }
    }

    /// The relation `name` of `row`. Rows that ask at the same moment share one
    /// query, so a list of posts with their authors takes two queries.
    #[doc(hidden)]
    pub async fn relation<M: Model + Clone, T: Loaded>(row: &M, name: &'static str, field: fn(&mut M) -> &mut T) -> Result<T> {
        let mut row = row.clone();
        let there = std::mem::take(field(&mut row));
        if there.is_loaded() {
            return Ok(there);
        }
        let new = || Arc::new(DataLoader::new(Relation(name), chyabrung_db::task::spawn));
        let slot = format!("chy:graphql:{}:{name}", std::any::type_name::<M>());
        let loader = chyabrung_core::extract::request_local(&slot, new).unwrap_or_else(new);
        let key = Waiting { key: format!("{:?}", row.primary_key_value()), row };
        match loader.load_one(key).await {
            Ok(loaded) => Ok(loaded.map(|mut row| std::mem::take(field(&mut row))).unwrap_or_default()),
            Err(e) => Err(Error::new(e.status(), e.message()).with_code(e.code().to_string())),
        }
    }
}
