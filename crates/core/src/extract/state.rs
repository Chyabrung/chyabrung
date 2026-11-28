//! Application state and request extensions.

use super::FromRequestParts;
use crate::error::{Error, Result};
use http::request::Parts;
use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::Arc;

/// A type map holding application-wide shared state.
///
/// Register values with [`App::state`](crate::App::state) and read them
/// with the [`State`] extractor.
#[derive(Clone, Default)]
pub struct StateMap {
    map: HashMap<TypeId, Arc<dyn Any + Send + Sync>>,
}

impl std::fmt::Debug for StateMap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StateMap").field("len", &self.map.len()).finish()
    }
}

impl StateMap {
    /// An empty map.
    pub fn new() -> Self {
        Self::default()
    }
    /// Insert a value (replacing any previous value of the same type).
    pub fn insert<T: Send + Sync + 'static>(&mut self, value: T) {
        self.map.insert(TypeId::of::<T>(), Arc::new(value));
    }
    /// Get a reference to a value.
    pub fn get<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.map.get(&TypeId::of::<T>()).and_then(|v| v.downcast_ref::<T>())
    }
    /// Whether the map contains a value of type `T`.
    pub fn contains<T: Send + Sync + 'static>(&self) -> bool {
        self.map.contains_key(&TypeId::of::<T>())
    }
}

/// Per-app data shared with every request (one extension insert per request):
/// the state map, the body limit and the named-route table.
#[derive(Debug)]
pub struct AppContext {
    pub(crate) state: StateMap,
    pub(crate) body_limit: usize,
    pub(crate) names: Arc<crate::router::UrlFor>,
}

impl AppContext {
    /// The state map.
    pub fn state(&self) -> &StateMap {
        &self.state
    }
    /// The body limit in bytes.
    pub fn body_limit(&self) -> usize {
        self.body_limit
    }
    /// Named routes.
    pub fn urls(&self) -> &crate::router::UrlFor {
        &self.names
    }
}

/// The [`AppContext`] of a request, if it went through an [`AppService`](crate::AppService).
pub fn app_context(ext: &http::Extensions) -> Option<&AppContext> {
    ext.get::<Arc<AppContext>>().map(|a| &**a)
}

tokio::task_local! {
    static CURRENT_APP: Arc<AppContext>;
}

/// Run `fut` with `ctx` as the current app (done for every request).
pub(crate) async fn with_app_context<F: std::future::Future>(ctx: Arc<AppContext>, fut: F) -> F::Output {
    CURRENT_APP.scope(ctx, fut).await
}

/// State registered with `App::state(value)` on the app handling the
/// current request, without an extractor. `None` outside a request (for
/// example in a `tokio::spawn`ed task or a background job).
///
/// This is how `Post::find(id)` finds the app's `Db` on its own.
pub fn current_state<T: Clone + Send + Sync + 'static>() -> Option<T> {
    CURRENT_APP.try_with(|c| c.state.get::<T>().cloned()).ok().flatten()
}

/// Extract shared application state registered with `App::state(value)`.
///
/// ```
/// # use chyabrung_core::prelude::*;
/// #[derive(Clone)]
/// struct Greeting(&'static str);
/// async fn hello(State(g): State<Greeting>) -> &'static str { g.0 }
/// let app = App::new().state(Greeting("hi")).routes(|route| {
///     route.get("/", hello);
/// });
/// ```
#[derive(Debug, Clone, Copy)]
pub struct State<T>(pub T);

impl<T> std::ops::Deref for State<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Clone + Send + Sync + 'static> FromRequestParts for State<T> {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        state_from_parts::<T>(parts).map(State)
    }
}

/// Look up state of type `T` from request parts.
pub fn state_from_parts<T: Clone + Send + Sync + 'static>(parts: &Parts) -> Result<T> {
    app_context(&parts.extensions)
        .and_then(|c| c.state.get::<T>())
        .cloned()
        .ok_or_else(|| {
            Error::internal(format!(
                "State of type `{}` was not registered. Add it with `App::new().state(value)`.",
                std::any::type_name::<T>()
            ))
        })
}

/// Extract a value inserted into request extensions (usually by middleware).
#[derive(Debug, Clone, Copy)]
pub struct Extension<T>(pub T);

impl<T> std::ops::Deref for Extension<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Clone + Send + Sync + 'static> FromRequestParts for Extension<T> {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        parts.extensions.get::<T>().cloned().map(Extension).ok_or_else(|| {
            Error::internal(format!(
                "Extension of type `{}` is missing. Is the middleware that provides it installed?",
                std::any::type_name::<T>()
            ))
        })
    }
}
