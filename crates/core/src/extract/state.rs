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
pub struct AppContext {
    pub(crate) state: StateMap,
    pub(crate) body_limit: usize,
    pub(crate) names: Arc<crate::router::UrlFor>,
    pub(crate) views: crate::view::Views,
    pub(crate) lang: crate::lang::Lang,
    pub(crate) router: Arc<crate::router::CompiledRouter>,
    /// Address and folder of each `static_files`.
    pub(crate) static_dirs: Vec<(String, std::path::PathBuf)>,
    /// Address of each mount with files anyone may see, and how to find one.
    pub(crate) mounted_files: Vec<(String, crate::static_files::FileFinder)>,
    pub(crate) settings: crate::optimize::Settings,
}

impl std::fmt::Debug for AppContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppContext").field("state", &self.state).finish_non_exhaustive()
    }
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
    /// Whether `path` is answered by a file mount
    /// ([`App::mount`](crate::App::mount)), not by a route.
    pub fn is_mounted(&self, path: &str) -> bool {
        self.router.is_mounted(path)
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

type Locals = Arc<std::sync::Mutex<HashMap<(TypeId, String), Arc<dyn Any + Send + Sync>>>>;

tokio::task_local! {
    static CURRENT_APP: Arc<AppContext>;
    static REQUEST_LOCALS: Locals;
}

/// Run `fut` with `ctx` as the current app (done for every request).
pub(crate) async fn with_app_context<F: std::future::Future>(ctx: Arc<AppContext>, fut: F) -> F::Output {
    CURRENT_APP.scope(ctx, REQUEST_LOCALS.scope(Locals::default(), fut)).await
}

/// The app and per-request values of a request, carried into background tasks.
#[derive(Clone)]
pub(crate) struct RequestScope {
    app: Arc<AppContext>,
    locals: Locals,
}

/// The app handling the current request.
pub(crate) fn current_app() -> Option<Arc<AppContext>> {
    CURRENT_APP.try_with(Arc::clone).ok()
}

pub(crate) fn capture_request() -> Option<RequestScope> {
    let app = CURRENT_APP.try_with(Arc::clone).ok()?;
    let locals = REQUEST_LOCALS.try_with(Arc::clone).unwrap_or_default();
    Some(RequestScope { app, locals })
}

pub(crate) async fn scope_request<F: std::future::Future>(scope: RequestScope, fut: F) -> F::Output {
    CURRENT_APP.scope(scope.app, REQUEST_LOCALS.scope(scope.locals, fut)).await
}

/// A value kept for the rest of the current request, made by `init` the
/// first time `key` is asked for. `None` outside a request.
pub fn request_local<T: Clone + Send + Sync + 'static>(key: &str, init: impl FnOnce() -> T) -> Option<T> {
    REQUEST_LOCALS
        .try_with(|locals| {
            let mut map = locals.lock().unwrap_or_else(|e| e.into_inner());
            let entry = map.entry((TypeId::of::<T>(), key.to_string())).or_insert_with(|| Arc::new(init()));
            entry.downcast_ref::<T>().cloned()
        })
        .ok()
        .flatten()
}

/// Remember the query string of the request for [`query_without`].
pub(crate) fn share_query(uri: &http::Uri) {
    if let Some(query) = uri.query() {
        request_local::<Arc<str>>(QUERY, || query.into());
    }
}

const QUERY: &str = "chy:query";

/// The query values of the current request except `names`, ready to add to
/// a link: `&q=drum`, or nothing.
#[doc(hidden)]
pub fn query_without(names: &[&str]) -> String {
    let query = request_local::<Arc<str>>(QUERY, || "".into()).unwrap_or_default();
    let mut values: Vec<(String, String)> = serde_urlencoded::from_str(&query).unwrap_or_default();
    values.retain(|(key, _)| !names.contains(&key.as_str()));
    match serde_urlencoded::to_string(values) {
        Ok(rest) if !rest.is_empty() => format!("&{rest}"),
        _ => String::new(),
    }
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
