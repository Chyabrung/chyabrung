//! Routing: methods, path params, groups, prefixes and named routes.

use crate::error::{Error, Result};
use crate::handler::{into_endpoint, Endpoint, Handler};
use crate::middleware::{chain_names, wrap, BoxMiddleware, Middleware};
use crate::openapi::RouteDoc;
use crate::request::{MatchedPath, PathParams, Request};
use crate::response::{IntoResponse, Redirect, Response};
use http::{header, HeaderValue, Method, StatusCode};
use std::collections::HashMap;
use std::sync::Arc;

/// Something that registers routes on a router — implemented by the
/// `#[get]`, `#[post]`, ... attribute macros.
pub trait RouteDef {
    /// Register the route(s).
    fn register(self, router: Router) -> Router;
}

pub(crate) struct RouteEntry {
    pub(crate) method: Option<Method>,
    pub(crate) path: String,
    pub(crate) endpoint: Endpoint,
    /// OpenAPI details; `None` for raw endpoints (static files, internals),
    /// which are left out of the spec.
    pub(crate) doc: Option<RouteDoc>,
    /// Route name set with `.name(...)`.
    pub(crate) name: Option<String>,
    /// Names of group/router middleware already wrapped around `endpoint`,
    /// outermost first (for `chy routes`).
    pub(crate) middleware: Vec<String>,
}

/// One row of [`App::route_table`](crate::App::route_table), as printed by `chy routes`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RouteInfo {
    /// `GET`, `POST`, ... or `ANY`.
    pub method: String,
    /// The path pattern, e.g. `/users/:id`.
    pub path: String,
    /// The route name, if one was given with `.name(...)`.
    pub name: Option<String>,
    /// Middleware that runs for this route, outermost first.
    pub middleware: Vec<String>,
}

/// A collection of routes, used for the app itself and for route groups.
///
/// ```
/// # use chyabrung_core::prelude::*;
/// let api = Router::new()
///     .get("/users", || async { "list" })
///     .get("/users/:id", |Path(id): Path<u32>| async move { format!("user {id}") })
///     .name("users.show");
/// let app = App::new().nest("/api", api);
/// ```
#[derive(Default)]
pub struct Router {
    prefix: String,
    routes: Vec<RouteEntry>,
    middleware: Vec<BoxMiddleware>,
    names: Vec<(String, String)>,
    fallback: Option<Endpoint>,
    errors: Vec<String>,
}

impl std::fmt::Debug for Router {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let routes: Vec<String> = self
            .routes
            .iter()
            .map(|r| format!("{} {}", r.method.as_ref().map(Method::as_str).unwrap_or("ANY"), r.path))
            .collect();
        f.debug_struct("Router").field("routes", &routes).finish()
    }
}

/// Join a prefix and a path into a normalized path.
pub fn join_path(prefix: &str, path: &str) -> String {
    let prefix = prefix.trim_end_matches('/');
    let path = path.trim_start_matches('/');
    let joined = if path.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}/{path}")
    };
    if joined.is_empty() {
        "/".to_string()
    } else if joined.starts_with('/') {
        joined
    } else {
        format!("/{joined}")
    }
}

/// Convert `:param` / `*rest` syntax into matchit's `{param}` / `{*rest}`.
pub(crate) fn to_matchit(path: &str) -> String {
    path.split('/')
        .map(|seg| {
            if let Some(name) = seg.strip_prefix(':') {
                format!("{{{name}}}")
            } else if let Some(name) = seg.strip_prefix('*') {
                let name = if name.is_empty() { "rest" } else { name };
                format!("{{*{name}}}")
            } else {
                seg.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

macro_rules! method_fns {
    ($($name:ident => $method:ident),*) => {
        $(
            #[doc = concat!("Register a `", stringify!($method), "` route.")]
            pub fn $name<H: Handler<T>, T: 'static>(self, path: &str, handler: H) -> Self {
                self.route(Method::$method, path, handler)
            }
        )*
    };
}

impl Router {
    /// An empty router.
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a handler for a method and path.
    pub fn route<H: Handler<T>, T: 'static>(self, method: Method, path: &str, handler: H) -> Self {
        self.endpoint(Some(method), path, into_endpoint(handler)).documented()
    }

    /// Register a handler for any method.
    pub fn any<H: Handler<T>, T: 'static>(self, path: &str, handler: H) -> Self {
        self.endpoint(None, path, into_endpoint(handler)).documented()
    }

    fn documented(mut self) -> Self {
        if let Some(r) = self.routes.last_mut() {
            r.doc.get_or_insert_with(RouteDoc::default);
        }
        self
    }

    /// Describe the most recently added route in the OpenAPI spec
    /// (see [`App::openapi`](crate::App::openapi)).
    ///
    /// ```
    /// # use chyabrung_core::prelude::*;
    /// let r = Router::new()
    ///     .get("/health", || async { "ok" })
    ///     .doc(|d| d.summary("Health check").tag("System"));
    /// ```
    pub fn doc(mut self, f: impl FnOnce(RouteDoc) -> RouteDoc) -> Self {
        match self.routes.last_mut() {
            Some(r) => r.doc = Some(f(r.doc.take().unwrap_or_default())),
            None => self.errors.push("`.doc(...)` called before any route was added".into()),
        }
        self
    }

    /// Routes that appear in the OpenAPI spec: `(method, path, doc)`.
    pub fn documented_routes(&self) -> Vec<(Option<&str>, &str, &RouteDoc)> {
        self.routes
            .iter()
            .filter_map(|r| r.doc.as_ref().map(|d| (r.method.as_ref().map(Method::as_str), r.path.as_str(), d)))
            .collect()
    }

    method_fns!(get => GET, post => POST, put => PUT, patch => PATCH, delete => DELETE, head => HEAD, options => OPTIONS);

    /// Register a raw [`Endpoint`].
    pub fn endpoint(mut self, method: Option<Method>, path: &str, endpoint: Endpoint) -> Self {
        let path = join_path(&self.prefix, path);
        self.routes.push(RouteEntry { method, path, endpoint, doc: None, name: None, middleware: Vec::new() });
        self
    }

    /// Name the most recently added route so URLs can be generated with
    /// [`UrlFor`].
    pub fn name(mut self, name: impl Into<String>) -> Self {
        let name = name.into();
        match self.routes.last_mut() {
            Some(r) => {
                let path = r.path.clone();
                r.name = Some(name.clone());
                self.names.push((name, path));
            }
            None => self.errors.push(format!("`.name(\"{name}\")` called before any route was added")),
        }
        self
    }

    /// Add middleware to every route of this router (applied when the
    /// router is merged into a parent or the app).
    pub fn middleware<M: Middleware>(mut self, m: M) -> Self {
        self.middleware.push(Arc::new(m));
        self
    }

    /// Add a group of routes under a prefix. Middleware added inside the
    /// closure only applies to the group.
    ///
    /// ```
    /// # use chyabrung_core::prelude::*;
    /// let r = Router::new().group("/admin", |r| r.get("/stats", || async { "stats" }));
    /// ```
    pub fn group(self, prefix: &str, f: impl FnOnce(Router) -> Router) -> Self {
        let child = Router { prefix: join_path(&self.prefix, prefix), ..Router::default() };
        let child = f(child);
        self.absorb(child, false)
    }

    /// Mount another router under a prefix.
    pub fn nest(self, prefix: &str, mut other: Router) -> Self {
        let full = join_path(&self.prefix, prefix);
        for r in &mut other.routes {
            r.path = join_path(&full, &r.path);
        }
        for (_, p) in &mut other.names {
            *p = join_path(&full, p);
        }
        self.absorb(other, false)
    }

    /// Merge another router's routes (paths are kept as-is).
    pub fn merge(self, other: Router) -> Self {
        self.absorb(other, true)
    }

    fn absorb(mut self, child: Router, keep_fallback: bool) -> Self {
        let chain = child.middleware;
        let chain_label = chain_names(&chain);
        for r in child.routes {
            let endpoint = wrap(chain.clone(), r.endpoint);
            let mut middleware = chain_label.clone();
            middleware.extend(r.middleware);
            self.routes.push(RouteEntry { method: r.method, path: r.path, endpoint, doc: r.doc, name: r.name, middleware });
        }
        self.names.extend(child.names);
        self.errors.extend(child.errors);
        if keep_fallback && self.fallback.is_none() {
            self.fallback = child.fallback.map(|f| wrap(chain, f));
        }
        self
    }

    /// Register routes defined with the `#[get]`-style attribute macros.
    pub fn mount<R: RouteDef>(self, route: R) -> Self {
        route.register(self)
    }

    /// Handler for requests that match no route (default: JSON 404).
    pub fn fallback<H: Handler<T>, T: 'static>(mut self, handler: H) -> Self {
        self.fallback = Some(into_endpoint(handler));
        self
    }

    /// List registered routes as `(method, path)`.
    pub fn routes(&self) -> Vec<(String, String)> {
        self.routes
            .iter()
            .map(|r| (r.method.as_ref().map(|m| m.to_string()).unwrap_or_else(|| "ANY".into()), r.path.clone()))
            .collect()
    }

    /// Every route with its name and middleware; `outer` is middleware that
    /// wraps this router from the outside (the app's global middleware).
    pub fn route_table(&self, outer: &[String]) -> Vec<RouteInfo> {
        let own = chain_names(&self.middleware);
        self.routes
            .iter()
            .map(|r| RouteInfo {
                method: r.method.as_ref().map(|m| m.to_string()).unwrap_or_else(|| "ANY".into()),
                path: r.path.clone(),
                name: r.name.clone(),
                middleware: outer.iter().chain(&own).chain(&r.middleware).cloned().collect(),
            })
            .collect()
    }

    pub(crate) fn take_middleware(&mut self) -> Vec<BoxMiddleware> {
        std::mem::take(&mut self.middleware)
    }

    pub(crate) fn compile(mut self) -> Result<CompiledRouter> {
        if let Some(e) = self.errors.first() {
            return Err(Error::internal(format!("Invalid routes: {e}")));
        }
        let chain = std::mem::take(&mut self.middleware);
        let mut matcher = matchit::Router::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        let mut table: Vec<MethodTable> = Vec::new();
        for r in self.routes {
            let endpoint = wrap(chain.clone(), r.endpoint);
            let idx = match index.get(&r.path) {
                Some(i) => *i,
                None => {
                    let i = table.len();
                    matcher.insert(to_matchit(&r.path), i).map_err(|e| {
                        Error::internal(format!("Route conflict for `{}`: {e}", r.path))
                    })?;
                    index.insert(r.path.clone(), i);
                    table.push(MethodTable { pattern: Arc::from(r.path.as_str()), methods: Vec::new(), any: None });
                    i
                }
            };
            let entry = &mut table[idx];
            match r.method {
                Some(m) => {
                    if entry.methods.iter().any(|(em, _)| *em == m) {
                        return Err(Error::internal(format!(
                            "Duplicate route: {m} {} is registered twice",
                            r.path
                        )));
                    }
                    entry.methods.push((m, endpoint));
                }
                None => entry.any = Some(endpoint),
            }
        }
        let names: HashMap<String, String> = self.names.into_iter().collect();
        Ok(CompiledRouter {
            matcher,
            table,
            fallback: self.fallback.map(|f| wrap(chain, f)),
            names: Arc::new(UrlFor { names }),
        })
    }
}

struct MethodTable {
    pattern: Arc<str>,
    methods: Vec<(Method, Endpoint)>,
    any: Option<Endpoint>,
}

impl MethodTable {
    fn find(&self, m: &Method) -> Option<&Endpoint> {
        self.methods.iter().find(|(em, _)| em == m).map(|(_, e)| e).or(self.any.as_ref())
    }
    fn allow(&self) -> String {
        let mut v: Vec<&str> = self.methods.iter().map(|(m, _)| m.as_str()).collect();
        if v.contains(&"GET") && !v.contains(&"HEAD") {
            v.push("HEAD");
        }
        v.push("OPTIONS");
        v.join(", ")
    }
}

pub(crate) struct CompiledRouter {
    matcher: matchit::Router<usize>,
    table: Vec<MethodTable>,
    fallback: Option<Endpoint>,
    pub(crate) names: Arc<UrlFor>,
}

impl CompiledRouter {
    pub(crate) async fn dispatch(&self, mut req: Request) -> Response {
        let found = match self.matcher.at(req.uri().path()) {
            Ok(m) => {
                let params: Vec<(String, String)> = m
                    .params
                    .iter()
                    .map(|(k, v)| {
                        (k.to_string(), percent_encoding::percent_decode_str(v).decode_utf8_lossy().into_owned())
                    })
                    .collect();
                Some((*m.value, params))
            }
            Err(_) => None,
        };
        let Some((idx, params)) = found else {
            let path = req.uri().path();
            if path.len() > 1 && path.ends_with('/') && self.matcher.at(path.trim_end_matches('/')).is_ok() {
                let mut target = path.trim_end_matches('/').to_string();
                if let Some(q) = req.uri().query() {
                    target.push('?');
                    target.push_str(q);
                }
                return Redirect::permanent(target).into_response();
            }
            return match &self.fallback {
                Some(f) => f(req).await,
                None => Error::not_found(format!("No route for {} {}", req.method(), req.uri().path())).into_response(),
            };
        };
        let entry = &self.table[idx];
        if !params.is_empty() {
            req.extensions_mut().insert(PathParams(params));
        }
        req.extensions_mut().insert(MatchedPath(entry.pattern.clone()));
        let method = req.method().clone();
        if let Some(ep) = entry.find(&method) {
            return ep(req).await;
        }
        if method == Method::HEAD {
            if let Some(ep) = entry.find(&Method::GET) {
                let res = ep(req).await;
                let (parts, _) = res.into_parts();
                return Response::from_parts(parts, crate::body::Body::empty());
            }
        }
        let allow = entry.allow();
        if method == Method::OPTIONS {
            let mut res = StatusCode::NO_CONTENT.into_response();
            if let Ok(v) = HeaderValue::from_str(&allow) {
                res.headers_mut().insert(header::ALLOW, v);
            }
            return res;
        }
        let mut err = Error::new(
            StatusCode::METHOD_NOT_ALLOWED,
            format!("Method {method} is not allowed for {}. Allowed: {allow}", entry.pattern),
        );
        if let Ok(v) = HeaderValue::from_str(&allow) {
            err = err.with_header(header::ALLOW, v);
        }
        err.into_response()
    }
}

/// URL generator for named routes, available as an extractor.
///
/// ```
/// # use chyabrung_core::prelude::*;
/// async fn link(urls: UrlFor) -> Result<String> {
///     urls.url("users.show", &[("id", "5")])
/// }
/// ```
#[derive(Debug, Clone, Default)]
pub struct UrlFor {
    names: HashMap<String, String>,
}

impl UrlFor {
    /// Build the URL for a named route, substituting `:params`.
    pub fn url(&self, name: &str, params: &[(&str, &str)]) -> Result<String> {
        let pattern = self
            .names
            .get(name)
            .ok_or_else(|| Error::internal(format!("No route named `{name}`")))?;
        let mut out = Vec::new();
        for seg in pattern.split('/') {
            let key = seg
                .strip_prefix(':')
                .or_else(|| seg.strip_prefix('*'))
                .or_else(|| seg.strip_prefix("{*").and_then(|s| s.strip_suffix('}')))
                .or_else(|| seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')));
            match key {
                Some(k) => {
                    let v = params
                        .iter()
                        .find(|(pk, _)| *pk == k)
                        .map(|(_, v)| *v)
                        .ok_or_else(|| Error::internal(format!("Missing parameter `{k}` for route `{name}`")))?;
                    out.push(
                        percent_encoding::utf8_percent_encode(v, percent_encoding::NON_ALPHANUMERIC)
                            .to_string(),
                    );
                }
                None => out.push(seg.to_string()),
            }
        }
        Ok(out.join("/"))
    }

    /// Whether a route with this name exists.
    pub fn has(&self, name: &str) -> bool {
        self.names.contains_key(name)
    }
}

impl crate::extract::FromRequestParts for UrlFor {
    async fn from_request_parts(parts: &mut http::request::Parts) -> Result<Self> {
        Ok(crate::extract::app_context(&parts.extensions).map(|c| c.urls().clone()).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins() {
        assert_eq!(join_path("", "/"), "/");
        assert_eq!(join_path("/api/v1", "/users"), "/api/v1/users");
        assert_eq!(join_path("/api/", "/"), "/api");
        assert_eq!(join_path("api", "x"), "/api/x");
    }

    #[test]
    fn converts_syntax() {
        assert_eq!(to_matchit("/users/:id/posts/:post"), "/users/{id}/posts/{post}");
        assert_eq!(to_matchit("/files/*path"), "/files/{*path}");
        assert_eq!(to_matchit("/x/{id}"), "/x/{id}");
    }

    #[test]
    fn url_for() {
        let mut names = HashMap::new();
        names.insert("u".to_string(), "/users/:id/posts/:slug".to_string());
        let u = UrlFor { names };
        assert_eq!(u.url("u", &[("id", "5"), ("slug", "a b")]).ok().as_deref(), Some("/users/5/posts/a%20b"));
        assert!(u.url("u", &[("id", "5")]).is_err());
        assert!(u.url("nope", &[]).is_err());
    }
}
