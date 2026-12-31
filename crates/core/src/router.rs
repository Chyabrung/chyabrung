//! Routing: methods, path params, groups, prefixes and named routes.

use crate::error::{Error, Result};
use crate::handler::{into_endpoint, Endpoint, Handler};
use crate::middleware::{chain_names, wrap, BoxMiddleware, Cors, Middleware};
use crate::openapi::RouteDoc;
use crate::request::{MatchedPath, PathParams, Request};
use crate::response::{IntoResponse, Redirect, Response};
use http::{header, HeaderValue, Method, StatusCode};
use std::collections::HashMap;
use std::sync::Arc;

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
    /// Kinds of group middleware this route leaves out.
    pub(crate) without: Vec<std::any::TypeId>,
    /// The outermost `cors()` around `endpoint`; it answers preflights.
    pub(crate) cors: Option<BoxMiddleware>,
}

/// The outermost `cors()` of a middleware chain.
fn find_cors(chain: &[BoxMiddleware]) -> Option<BoxMiddleware> {
    chain.iter().find(|m| m.kind() == std::any::TypeId::of::<Cors>()).cloned()
}

impl RouteEntry {
    /// The middleware of a group that runs for this route.
    fn chain(&self, group: &[BoxMiddleware]) -> Vec<BoxMiddleware> {
        group
            .iter()
            .filter(|m| !self.without.contains(&m.kind()))
            .cloned()
            .collect()
    }
}

/// One row of [`App::route_table`](crate::App::route_table), as printed by `chy routes`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RouteInfo {
    /// `GET`, `POST`, ... or `ANY`.
    pub method: String,
    /// The path pattern, e.g. `/users/{id}`.
    pub path: String,
    /// The route name, if one was given with `.name(...)`.
    pub name: Option<String>,
    /// Middleware that runs for this route, outermost first.
    pub middleware: Vec<String>,
}

/// The route table behind [`App`](crate::App) and [`Route`](crate::Route).
/// Apps add routes with [`App::routes`](crate::App::routes); this type is
/// for extensions (static files, pages, API docs).
#[derive(Default)]
pub struct Router {
    prefix: String,
    routes: Vec<RouteEntry>,
    middleware: Vec<BoxMiddleware>,
    names: Vec<(String, String)>,
    fallback: Option<Endpoint>,
    mounts: Vec<(String, Endpoint)>,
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

/// Check a path pattern: parameters are `{name}`, and `{*name}` (the rest of
/// the path) may only be the last segment.
pub(crate) fn check_path(path: &str) -> std::result::Result<(), String> {
    let segments: Vec<&str> = path.split('/').collect();
    for (i, seg) in segments.iter().enumerate() {
        if let Some(name) = seg.strip_prefix(':') {
            return Err(format!("`{path}`: write the parameter as `{{{name}}}`, not `:{name}`"));
        }
        if let Some(name) = seg.strip_prefix('*') {
            let name = if name.is_empty() { "rest" } else { name };
            return Err(format!("`{path}`: write the rest of the path as `{{*{name}}}`, not `*{name}`"));
        }
        if seg.starts_with("{*") && i + 1 != segments.len() {
            return Err(format!("`{path}`: `{seg}` matches the rest of the path, so it must be the last segment"));
        }
    }
    Ok(())
}

impl Router {
    /// An empty router.
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a handler for a method (`None`: any method) and path. The
    /// handler's own API docs (from `#[controller]`) are kept.
    pub fn route<H: Handler<T>, T: 'static>(self, method: Option<Method>, path: &str, handler: H) -> Self {
        let doc = handler.doc(method.as_ref().map(Method::as_str).unwrap_or("GET")).unwrap_or_default();
        let mut router = self.endpoint(method, path, into_endpoint(handler));
        if let Some(r) = router.routes.last_mut() {
            r.doc = Some(doc);
        }
        router
    }

    /// How many routes there are (positions for the `*_at` helpers).
    pub(crate) fn len(&self) -> usize {
        self.routes.len()
    }

    /// Name the route at `idx`.
    pub(crate) fn name_at(&mut self, idx: usize, name: String) {
        if let Some(r) = self.routes.get_mut(idx) {
            if let Some(old) = r.name.replace(name.clone()) {
                self.names.retain(|(n, _)| *n != old);
            }
            self.names.push((name, r.path.clone()));
        }
    }

    /// Wrap the route at `idx` in middleware (inside any added before).
    pub(crate) fn middleware_at(&mut self, idx: usize, m: BoxMiddleware) {
        if let Some(r) = self.routes.get_mut(idx) {
            r.middleware.extend(chain_names(std::slice::from_ref(&m)));
            if r.cors.is_none() {
                r.cors = find_cors(std::slice::from_ref(&m));
            }
            r.endpoint = wrap(vec![m], r.endpoint.clone());
        }
    }

    /// Leave out group middleware of this kind for the route at `idx`.
    pub(crate) fn without_middleware_at(&mut self, idx: usize, kind: std::any::TypeId) {
        if let Some(r) = self.routes.get_mut(idx) {
            r.without.push(kind);
        }
    }

    /// Change the API docs of the route at `idx`.
    pub(crate) fn doc_at(&mut self, idx: usize, f: impl FnOnce(RouteDoc) -> RouteDoc) {
        if let Some(r) = self.routes.get_mut(idx) {
            r.doc = Some(f(r.doc.take().unwrap_or_default()));
        }
    }

    /// Put `prefix` in front of every route name (for named groups).
    pub(crate) fn prefix_names(&mut self, prefix: &str) {
        for r in &mut self.routes {
            if let Some(n) = &mut r.name {
                *n = format!("{prefix}{n}");
            }
        }
        for (n, _) in &mut self.names {
            *n = format!("{prefix}{n}");
        }
    }

    /// An empty router whose routes start with `prefix` (for groups).
    pub(crate) fn with_prefix(prefix: &str) -> Self {
        Router { prefix: prefix.to_string(), ..Router::default() }
    }

    /// This router's path prefix.
    pub(crate) fn prefix(&self) -> &str {
        &self.prefix
    }

    /// Add group middleware (applied when the router is absorbed).
    pub(crate) fn push_middleware(&mut self, m: BoxMiddleware) {
        self.middleware.push(m);
    }

    /// Record a mistake in the route definitions; reported when the app starts.
    pub(crate) fn error(&mut self, e: String) {
        self.errors.push(e);
    }

    /// Routes that appear in the OpenAPI spec: `(method, path, doc)`.
    pub fn documented_routes(&self) -> Vec<(Option<&str>, &str, &RouteDoc)> {
        self.routes
            .iter()
            .filter_map(|r| r.doc.as_ref().map(|d| (r.method.as_ref().map(Method::as_str), r.path.as_str(), d)))
            .collect()
    }


    /// Register a raw [`Endpoint`].
    pub fn endpoint(mut self, method: Option<Method>, path: &str, endpoint: Endpoint) -> Self {
        let path = join_path(&self.prefix, path);
        if let Err(e) = check_path(&path) {
            self.errors.push(e);
        }
        self.routes.push(RouteEntry { method, path, endpoint, doc: None, name: None, middleware: Vec::new(), without: Vec::new(), cors: None });
        self
    }

    /// Add middleware to every route of this router (applied when the
    /// router is merged into a parent or the app).
    pub fn middleware<M: Middleware>(mut self, m: M) -> Self {
        self.middleware.push(Arc::new(m));
        self
    }

    /// Add a child router's routes, wrapped in its middleware.
    pub(crate) fn absorb(mut self, child: Router, keep_fallback: bool) -> Self {
        let chain = child.middleware;
        for mut r in child.routes {
            let own = r.chain(&chain);
            let mut middleware = chain_names(&own);
            middleware.append(&mut r.middleware);
            let cors = find_cors(&own).or(r.cors);
            let endpoint = wrap(own, r.endpoint);
            self.routes.push(RouteEntry { method: r.method, path: r.path, endpoint, doc: r.doc, name: r.name, middleware, without: r.without, cors });
        }
        self.names.extend(child.names);
        self.errors.extend(child.errors);
        if keep_fallback && self.fallback.is_none() {
            self.fallback = child.fallback.map(|f| wrap(chain, f));
        }
        self
    }

    /// Handler for requests that match no route (default: JSON 404).
    pub fn fallback<H: Handler<T>, T: 'static>(mut self, handler: H) -> Self {
        self.fallback = Some(into_endpoint(handler));
        self
    }

    /// Answer every path under `prefix` that no route matches (file mounts).
    /// The rest of the path is the `path` parameter in [`PathParams`]. The
    /// endpoint gets every method and must check access itself: CSRF
    /// protection does not apply to it.
    pub fn mount(mut self, prefix: &str, endpoint: Endpoint) -> Self {
        let prefix = join_path("", prefix.trim_end_matches('/'));
        if prefix == "/" {
            self.errors.push("files can't be mounted at `/`; use a path like `/images`".into());
        } else if self.mounts.iter().any(|(p, _)| *p == prefix) {
            self.errors.push(format!("two sets of files are mounted at `{prefix}`"));
        } else {
            self.mounts.push((prefix, endpoint));
        }
        self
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
            let cors = find_cors(&chain).or(r.cors);
            let endpoint = wrap(chain.clone(), r.endpoint);
            let idx = match index.get(&r.path) {
                Some(i) => *i,
                None => {
                    let i = table.len();
                    matcher.insert(r.path.as_str(), i).map_err(|e| {
                        Error::internal(format!("Route conflict for `{}`: {e}", r.path))
                    })?;
                    index.insert(r.path.clone(), i);
                    table.push(MethodTable { pattern: Arc::from(r.path.as_str()), methods: Vec::new(), any: None, cors: Vec::new() });
                    i
                }
            };
            let entry = &mut table[idx];
            if let Some(cors) = cors {
                entry.cors.push((r.method.clone(), cors));
            }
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
        let mut mounts: Vec<(String, Endpoint)> =
            self.mounts.into_iter().map(|(p, e)| (p, wrap(chain.clone(), e))).collect();
        mounts.sort_by_key(|(p, _)| std::cmp::Reverse(p.len()));
        Ok(CompiledRouter {
            matcher,
            table,
            mounts,
            fallback: self.fallback.map(|f| wrap(chain, f)),
            names: Arc::new(UrlFor { names }),
        })
    }
}

struct MethodTable {
    pattern: Arc<str>,
    methods: Vec<(Method, Endpoint)>,
    any: Option<Endpoint>,
    /// The `cors()` of each method's route (`None`: any method).
    cors: Vec<(Option<Method>, BoxMiddleware)>,
}

impl MethodTable {
    fn find(&self, m: &Method) -> Option<&Endpoint> {
        self.methods.iter().find(|(em, _)| em == m).map(|(_, e)| e).or(self.any.as_ref())
    }
    /// The `cors()` that answers this request, if it is a browser's preflight
    /// for a route that has one. Routes with their own `OPTIONS` handler
    /// answer it themselves.
    fn preflight(&self, req: &Request) -> Option<BoxMiddleware> {
        if req.method() != Method::OPTIONS || !req.headers().contains_key(header::ORIGIN) {
            return None;
        }
        let wanted = req.headers().get(header::ACCESS_CONTROL_REQUEST_METHOD)?;
        let wanted = Method::from_bytes(wanted.as_bytes()).ok()?;
        let has = |m: &Method| self.methods.iter().any(|(em, _)| em == m);
        if has(&Method::OPTIONS) {
            return None;
        }
        let route = if has(&wanted) {
            Some(wanted)
        } else if self.any.is_some() {
            None
        } else if wanted == Method::HEAD {
            Some(Method::GET)
        } else {
            return None;
        };
        self.cors.iter().find(|(m, _)| *m == route).map(|(_, c)| c.clone())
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
    /// Longest prefix first.
    mounts: Vec<(String, Endpoint)>,
    fallback: Option<Endpoint>,
    pub(crate) names: Arc<UrlFor>,
}

impl CompiledRouter {
    /// The mount serving `path` and the rest of the path after its prefix.
    fn mount<'p>(&self, path: &'p str) -> Option<(&Endpoint, &'p str)> {
        self.mounts.iter().find_map(|(prefix, ep)| {
            let rest = path.strip_prefix(prefix.as_str())?.strip_prefix('/')?;
            Some((ep, rest))
        })
    }

    /// Whether `path` is answered by a mount, not by a route.
    pub(crate) fn is_mounted(&self, path: &str) -> bool {
        self.matcher.at(path).is_err() && self.mount(path).is_some()
    }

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
            if let Some((ep, rest)) = self.mount(req.uri().path()) {
                let rest = percent_encoding::percent_decode_str(rest).decode_utf8_lossy().into_owned();
                let ep = ep.clone();
                req.extensions_mut().insert(PathParams(vec![("path".to_string(), rest)]));
                return ep(req).await;
            }
            let path = req.uri().path();
            // Browsers read `//host` and `/\host` as another site.
            let leaves_site = path.get(1..).is_some_and(|rest| rest.starts_with(['/', '\\']));
            if path.len() > 1 && !leaves_site && path.ends_with('/') && self.matcher.at(path.trim_end_matches('/')).is_ok() {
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
        if let Some(cors) = entry.preflight(&req) {
            return cors.handle(req, Box::new(|_| Box::pin(async { StatusCode::NO_CONTENT.into_response() }))).await;
        }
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
    /// Build the URL for a named route, filling in its `{params}`.
    pub fn url(&self, name: &str, params: &[(&str, &str)]) -> Result<String> {
        let pattern = self
            .names
            .get(name)
            .ok_or_else(|| Error::internal(format!("No route named `{name}`")))?;
        let mut out = Vec::new();
        for seg in pattern.split('/') {
            let key = seg.strip_prefix("{*").or_else(|| seg.strip_prefix('{')).and_then(|s| s.strip_suffix('}'));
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

    pub(crate) fn path(&self, name: &str) -> Option<&str> {
        self.names.get(name).map(String::as_str)
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.names.keys().map(String::as_str)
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
    fn checks_paths() {
        assert!(check_path("/users/{id}/posts/{post}").is_ok());
        assert!(check_path("/files/{*path}").is_ok());
        let e = check_path("/users/:id").unwrap_err();
        assert!(e.contains("`{id}`"), "{e}");
        assert!(check_path("/files/*path").unwrap_err().contains("`{*path}`"));
        assert!(check_path("/files/{*path}/x").is_err());
    }

    #[test]
    fn url_for() {
        let mut names = HashMap::new();
        names.insert("u".to_string(), "/users/{id}/posts/{slug}".to_string());
        let u = UrlFor { names };
        assert_eq!(u.url("u", &[("id", "5"), ("slug", "a b")]).ok().as_deref(), Some("/users/5/posts/a%20b"));
        assert!(u.url("u", &[("id", "5")]).is_err());
        assert!(u.url("nope", &[]).is_err());
    }
}
