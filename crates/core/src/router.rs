//! Routing: methods, path params, groups, prefixes and named routes.

use crate::error::{Error, Result};
use crate::handler::{into_endpoint, Endpoint, Handler};
use crate::middleware::{chain_names, wrap, BoxMiddleware, Cors, Middleware};
use crate::openapi::RouteDoc;
use crate::request::{MatchedPath, PathParams, Request};
use crate::response::{IntoResponse, Redirect, Response};
use crate::route_rules::{self, ApiVersion, Rule, Version};
use futures_util::future::BoxFuture;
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
    /// What answers it, as in [`RouteInfo::handler`].
    pub(crate) handler: Option<String>,
    /// Names of the middleware of this route, outermost first (for `chy routes`).
    pub(crate) middleware: Vec<String>,
    /// The route's own middleware, outermost first, not yet wrapped around `endpoint`.
    pub(crate) own: Vec<BoxMiddleware>,
    /// Kinds of group middleware this route leaves out.
    pub(crate) without: Vec<std::any::TypeId>,
    /// The outermost `cors()` around `endpoint`; it answers preflights.
    pub(crate) cors: Option<BoxMiddleware>,
    /// What the values of parameters must look like.
    pub(crate) rules: Vec<(String, Rule)>,
    pub(crate) version: Option<Version>,
}

/// The outermost `cors()` of a middleware chain.
fn find_cors(chain: &[BoxMiddleware]) -> Option<BoxMiddleware> {
    chain.iter().find(|m| m.kind() == std::any::TypeId::of::<Cors>()).cloned()
}

impl RouteEntry {
    /// Wrap the route in the middleware of its group that it does not leave
    /// out, and in its own inside that.
    fn close(&mut self, group: &[BoxMiddleware]) {
        let mut chain: Vec<BoxMiddleware> =
            group.iter().filter(|m| !self.without.contains(&m.kind())).cloned().collect();
        let mut names = chain_names(&chain);
        names.append(&mut self.middleware);
        self.middleware = names;
        chain.append(&mut self.own);
        if let Some(cors) = find_cors(&chain) {
            self.cors = Some(cors);
        }
        self.endpoint = wrap(chain, self.endpoint.clone());
    }

    /// Add a rule for a parameter. `false`: the path has no such parameter.
    fn add_rule(&mut self, name: &str, rule: Rule) -> bool {
        if !route_rules::params(&self.path).any(|p| p.name == name) {
            return false;
        }
        if let Some(doc) = &mut self.doc {
            doc.param_rule(name, rule.schema());
        }
        self.rules.retain(|(n, _)| n != name);
        self.rules.push((name.to_string(), rule));
        true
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
    /// The header that selects this route, when its version is not in the
    /// path: `x-api-version: 1`.
    pub version_header: Option<String>,
    /// What answers the route: `PostController::index`, `web::home`,
    /// `view:about` or `live:TodoList`. Closures and files have no name.
    pub handler: Option<String>,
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
        let Some(param) = route_rules::param(seg).filter(|p| p.optional) else { continue };
        if param.rest {
            return Err(format!("`{path}`: `{seg}` cannot be optional; add a second route for the path without it"));
        }
        if segments.get(i + 1).is_some_and(|next| !route_rules::param(next).is_some_and(|p| p.optional)) {
            return Err(format!("`{path}`: `{seg}` is optional, so only other optional parameters can follow it"));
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
        let name = handler.name();
        let mut router = self.endpoint(method, path, into_endpoint(handler));
        if let Some(r) = router.routes.last_mut() {
            r.doc = Some(doc);
            r.handler = name;
        }
        router
    }

    /// How many routes there are (positions for the `*_at` helpers).
    pub(crate) fn len(&self) -> usize {
        self.routes.len()
    }

    /// Say what answers the route at `idx`.
    pub(crate) fn handler_at(&mut self, idx: usize, handler: String) {
        if let Some(r) = self.routes.get_mut(idx) {
            r.handler = Some(handler);
        }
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
            r.middleware.push(m.name());
            r.own.push(m);
        }
    }

    /// Add a rule for a parameter of the route at `idx`. `false`: it has none
    /// with this name.
    pub(crate) fn rule_at(&mut self, idx: usize, name: &str, rule: Rule) -> bool {
        self.routes.get_mut(idx).is_some_and(|r| r.add_rule(name, rule))
    }

    /// The path of the route at `idx`.
    pub(crate) fn path_at(&self, idx: usize) -> &str {
        self.routes.get(idx).map_or("", |r| r.path.as_str())
    }

    /// Add a rule to every route with this parameter that has no rule of its
    /// own for it (for groups). `false`: no route has the parameter.
    pub(crate) fn rule_for_all(&mut self, name: &str, rule: &Rule) -> bool {
        let mut found = false;
        for r in &mut self.routes {
            found |= r.rules.iter().any(|(n, _)| n == name) || r.add_rule(name, rule.clone());
        }
        found
    }

    /// Set the version of every route that has none yet (for groups).
    pub(crate) fn version_for_all(&mut self, version: &Version) {
        for r in self.routes.iter_mut().filter(|r| r.version.is_none()) {
            if let (Some(header), Some(doc)) = (&version.header, &mut r.doc) {
                doc.version_header(header.as_str(), version.id.as_str(), !version.default);
            }
            r.version = Some(version.clone());
        }
    }

    /// Mark every route as deprecated in the API docs (for groups).
    pub(crate) fn deprecate_all(&mut self) {
        for idx in 0..self.routes.len() {
            if self.routes[idx].doc.is_some() {
                self.doc_at(idx, RouteDoc::deprecated);
            }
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
        self.routes.push(RouteEntry { method, path, endpoint, doc: None, name: None, handler: None, middleware: Vec::new(), own: Vec::new(), without: Vec::new(), cors: None, rules: Vec::new(), version: None });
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
            r.close(&chain);
            self.routes.push(r);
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

    pub(crate) fn has_mount(&self, prefix: &str) -> bool {
        self.mounts.iter().any(|(p, _)| p == prefix)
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
                version_header: r.version.as_ref().and_then(|v| Some(format!("{}: {}", v.header.as_ref()?, v.id))),
                handler: r.handler.clone(),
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
        let mut shapes: Vec<Shape> = Vec::new();
        for mut r in self.routes {
            r.close(&[]);
            let cors = find_cors(&chain).or(r.cors);
            let endpoint = wrap(chain.clone(), r.endpoint);
            for path in route_rules::expand(&r.path) {
                let (shape, names) = route_rules::shape(&path);
                let idx = match index.get(&shape) {
                    Some(i) => *i,
                    None => {
                        let i = shapes.len();
                        matcher
                            .insert(shape.as_str(), i)
                            .map_err(|e| Error::internal(format!("Route conflict for `{}`: {e}", r.path)))?;
                        index.insert(shape, i);
                        shapes.push(Shape { tables: Vec::new(), plain: false });
                        i
                    }
                };
                let rules: Vec<(usize, Rule)> = names
                    .iter()
                    .enumerate()
                    .filter_map(|(i, name)| Some((i, r.rules.iter().find(|(n, _)| n == name)?.1.clone())))
                    .collect();
                let wanted = MethodTable { pattern: Arc::from(r.path.as_str()), names, rules, version: r.version.clone(), methods: Vec::new(), any: None, cors: Vec::new() };
                let entry = shapes[idx].table(wanted, r.method.as_ref()).map_err(Error::internal)?;
                if let Some(cors) = &cors {
                    entry.cors.push((r.method.clone(), cors.clone()));
                }
                match &r.method {
                    Some(m) => entry.methods.push((m.clone(), endpoint.clone())),
                    None => entry.any = Some(endpoint.clone()),
                }
            }
        }
        for shape in &mut shapes {
            // Routes with rules are asked first, then those that take any value.
            shape.tables.sort_by_key(|t| (t.header_version().is_none(), std::cmp::Reverse(t.rules.len())));
            shape.plain = matches!(shape.tables.as_slice(), [t] if t.rules.is_empty() && t.header_version().is_none());
        }
        let others = other_shapes(&index, &shapes)?;
        let names: HashMap<String, String> = self.names.into_iter().collect();
        let mut mounts: Vec<(String, Endpoint)> =
            self.mounts.into_iter().map(|(p, e)| (p, wrap(chain.clone(), e))).collect();
        mounts.sort_by_key(|(p, _)| std::cmp::Reverse(p.len()));
        Ok(CompiledRouter {
            matcher,
            shapes,
            others,
            mounts,
            fallback: self.fallback.map(|f| wrap(chain, f)),
            names: Arc::new(UrlFor { names }),
        })
    }
}

/// The routes whose paths differ only in the names of their parameters.
struct Shape {
    tables: Vec<MethodTable>,
    /// One table without rules or versions: nothing to choose.
    plain: bool,
}

impl Shape {
    /// The table for a route like `wanted`, or what it conflicts with.
    fn table(&mut self, wanted: MethodTable, method: Option<&Method>) -> std::result::Result<&mut MethodTable, String> {
        let verb = method.map_or("ANY", Method::as_str);
        let mut same = None;
        for (i, t) in self.tables.iter().enumerate() {
            let taken = match method {
                Some(m) => t.methods.iter().any(|(tm, _)| tm == m),
                None => t.any.is_some(),
            };
            if t.pattern == wanted.pattern && t.rules == wanted.rules && t.version == wanted.version {
                if taken && method.is_some() {
                    return Err(format!("Duplicate route: {verb} {} is registered twice", t.pattern));
                }
                same = Some(i);
                continue;
            }
            if !taken || t.rules != wanted.rules {
                continue;
            }
            match (t.header_version(), wanted.header_version()) {
                (Some(a), Some(b)) if a.id != b.id => {
                    if a.default && b.default {
                        return Err(format!("Route conflict for `{}`: versions {} and {} are both the default; keep `.default_version()` on one", t.pattern, a.id, b.id));
                    }
                }
                (None, Some(_)) | (Some(_), None) => {}
                _ => {
                    let advice = if wanted.names.is_empty() {
                        "remove one of them"
                    } else {
                        "give one a rule, such as `.where_number(\"id\")`, or remove it"
                    };
                    return Err(format!("Route conflict: {verb} {} and {verb} {} match the same addresses; {advice}", t.pattern, wanted.pattern));
                }
            }
        }
        let i = same.unwrap_or_else(|| {
            self.tables.push(wanted);
            self.tables.len() - 1
        });
        Ok(&mut self.tables[i])
    }

    /// Whether a route accepts these values.
    fn accepts(&self, values: &[(String, String)]) -> bool {
        self.plain || self.tables.iter().any(|t| t.accepts(values))
    }
}

/// Where to look when the rules of the best match refuse a value: every shape
/// with parameters, in the order the matcher prefers them (plain text, then
/// `{id}`, then `{*rest}`). Empty when no route has rules.
fn other_shapes(index: &HashMap<String, usize>, shapes: &[Shape]) -> Result<Vec<(usize, matchit::Router<()>)>> {
    if shapes.iter().all(|s| s.tables.iter().all(|t| t.rules.is_empty())) {
        return Ok(Vec::new());
    }
    let mut list: Vec<(&String, usize)> = index.iter().map(|(shape, i)| (shape, *i)).filter(|(shape, _)| shape.contains('{')).collect();
    list.sort_by_cached_key(|(shape, i)| {
        let rank = |s: &str| if s.starts_with("{*") { 2 } else { u8::from(s.contains('{')) };
        (shape.split('/').map(rank).collect::<Vec<u8>>(), *i)
    });
    list.into_iter()
        .map(|(shape, i)| {
            let mut one = matchit::Router::new();
            one.insert(shape.as_str(), ()).map_err(|e| Error::internal(format!("Invalid route `{shape}`: {e}")))?;
            Ok((i, one))
        })
        .collect()
}

/// The decoded values of a match, named by their position.
fn values(params: &matchit::Params<'_, '_>) -> Vec<(String, String)> {
    params
        .iter()
        .map(|(k, v)| (k.to_string(), percent_encoding::percent_decode_str(v).decode_utf8_lossy().into_owned()))
        .collect()
}

struct MethodTable {
    pattern: Arc<str>,
    /// The names of the parameters, by position.
    names: Vec<String>,
    /// Rules for parameters, by position.
    rules: Vec<(usize, Rule)>,
    version: Option<Version>,
    methods: Vec<(Method, Endpoint)>,
    any: Option<Endpoint>,
    /// The `cors()` of each method's route (`None`: any method).
    cors: Vec<(Option<Method>, BoxMiddleware)>,
}

impl MethodTable {
    /// The version, when a header selects it.
    fn header_version(&self) -> Option<&Version> {
        self.version.as_ref().filter(|v| v.header.is_some())
    }
    fn accepts(&self, values: &[(String, String)]) -> bool {
        self.rules.iter().all(|(i, rule)| values.get(*i).is_some_and(|(_, v)| rule.passes(v)))
    }
    /// Tell the handler which route this is, with which values.
    fn describe(&self, req: &mut Request, values: Vec<(String, String)>) {
        let named = |(k, v): (String, String)| {
            let name = k.parse::<usize>().ok().and_then(|i| self.names.get(i)).cloned();
            (name.unwrap_or(k), v)
        };
        if !values.is_empty() {
            req.extensions_mut().insert(PathParams(values.into_iter().map(named).collect()));
        }
        req.extensions_mut().insert(MatchedPath(self.pattern.clone()));
        if let Some(version) = &self.version {
            req.extensions_mut().insert::<ApiVersion>(version.id.clone());
        }
    }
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
}

/// The `Allow` header for these routes.
fn allow(tables: &[&MethodTable]) -> String {
    let mut v: Vec<&str> = Vec::new();
    for (m, _) in tables.iter().flat_map(|t| &t.methods) {
        if !v.contains(&m.as_str()) {
            v.push(m.as_str());
        }
    }
    if v.contains(&"GET") && !v.contains(&"HEAD") {
        v.push("HEAD");
    }
    if !v.contains(&"OPTIONS") {
        v.push("OPTIONS");
    }
    v.join(", ")
}

/// The routes of the version this request names in its header.
fn of_version<'t>(tables: Vec<&'t MethodTable>, req: &Request) -> Result<Vec<&'t MethodTable>> {
    let Some(header) = tables.iter().find_map(|t| t.header_version()?.header.clone()) else { return Ok(tables) };
    let asked = tables.iter().find_map(|t| t.header_version()?.asked(req.headers()));
    let keep: Vec<&MethodTable> = tables
        .iter()
        .copied()
        .filter(|t| match t.header_version() {
            Some(v) => v.asked(req.headers()).map_or(v.default, |asked| v.id == asked),
            None => true,
        })
        .collect();
    let found = keep.iter().any(|t| t.header_version().is_some());
    if found || (asked.is_none() && !keep.is_empty()) {
        return Ok(keep);
    }
    let mut known: Vec<&str> = Vec::new();
    for v in tables.iter().filter_map(|t| t.header_version()) {
        if !known.contains(&v.id.as_str()) {
            known.push(v.id.as_str());
        }
    }
    let known = known.join(", ");
    Err(Error::bad_request(match asked {
        Some(asked) => format!("There is no version `{asked}` here. Send the header `{header}` with one of: {known}"),
        None => format!("Say which version you want: send the header `{header}` with one of: {known}"),
    }))
}

pub(crate) struct CompiledRouter {
    matcher: matchit::Router<usize>,
    shapes: Vec<Shape>,
    /// See [`other_shapes`].
    others: Vec<(usize, matchit::Router<()>)>,
    /// Longest prefix first.
    mounts: Vec<(String, Endpoint)>,
    fallback: Option<Endpoint>,
    pub(crate) names: Arc<UrlFor>,
}

impl CompiledRouter {
    /// The routes for `path` and the values of its parameters. When the rules
    /// of the best match refuse a value, the next route that fits is used.
    fn find(&self, path: &str) -> Option<(&Shape, Vec<(String, String)>)> {
        let best = self.matcher.at(path).ok()?;
        let shape = &self.shapes[*best.value];
        let found = values(&best.params);
        if shape.accepts(&found) {
            return Some((shape, found));
        }
        self.others.iter().filter(|(i, _)| i != best.value).find_map(|(i, matcher)| {
            let found = values(&matcher.at(path).ok()?.params);
            self.shapes[*i].accepts(&found).then(|| (&self.shapes[*i], found))
        })
    }

    /// The mount serving `path` and the rest of the path after its prefix.
    fn mount<'p>(&self, path: &'p str) -> Option<(&Endpoint, &'p str)> {
        self.mounts.iter().find_map(|(prefix, ep)| {
            let rest = path.strip_prefix(prefix.as_str())?.strip_prefix('/')?;
            Some((ep, rest))
        })
    }

    /// Whether `path` is answered by a mount, not by a route.
    pub(crate) fn is_mounted(&self, path: &str) -> bool {
        self.find(path).is_none() && self.mount(path).is_some()
    }

    pub(crate) async fn dispatch(&self, req: Request) -> Response {
        // One `await`, so that routing adds little to the stack of a handler.
        let Reply { answer, head, vary } = self.reply(req);
        let mut res = match answer {
            Answer::Ready(res) => res,
            Answer::Handler(handler) => handler.await,
        };
        if head {
            *res.body_mut() = crate::body::Body::empty();
        }
        if let Some(header) = vary {
            res.headers_mut().append(header::VARY, HeaderValue::from(header));
        }
        res
    }

    /// Choose what answers the request.
    fn reply(&self, mut req: Request) -> Reply {
        let Some((shape, values)) = self.find(req.uri().path()) else {
            if let Some((ep, rest)) = self.mount(req.uri().path()) {
                let rest = percent_encoding::percent_decode_str(rest).decode_utf8_lossy().into_owned();
                let ep = ep.clone();
                req.extensions_mut().insert(PathParams(vec![("path".to_string(), rest)]));
                return Reply::handler(ep(req));
            }
            let path = req.uri().path();
            // Browsers read `//host` and `/\host` as another site.
            let leaves_site = path.get(1..).is_some_and(|rest| rest.starts_with(['/', '\\']));
            if path.len() > 1 && !leaves_site && path.ends_with('/') && self.find(path.trim_end_matches('/')).is_some() {
                let mut target = path.trim_end_matches('/').to_string();
                if let Some(q) = req.uri().query() {
                    target.push('?');
                    target.push_str(q);
                }
                return Reply::ready(Redirect::permanent(target).into_response());
            }
            return match &self.fallback {
                Some(f) => Reply::handler(f(req)),
                None => Reply::ready(Error::not_found(format!("No route for {} {}", req.method(), req.uri().path())).into_response()),
            };
        };
        if shape.plain {
            return answer(&[&shape.tables[0]], req, values);
        }
        let tables: Vec<&MethodTable> = shape.tables.iter().filter(|t| t.accepts(&values)).collect();
        // Preflights cannot send the version: any route that allows it will do.
        if let Some((table, cors)) = tables.iter().find_map(|t| Some((t, t.preflight(&req)?))) {
            table.describe(&mut req, values);
            return preflight(cors, req);
        }
        let vary = tables.iter().find_map(|t| t.header_version()?.header.clone());
        let reply = match of_version(tables, &req) {
            Ok(tables) => answer(&tables, req, values),
            Err(e) => Reply::ready(e.into_response()),
        };
        Reply { vary, ..reply }
    }
}

enum Answer {
    Ready(Response),
    Handler(BoxFuture<'static, Response>),
}

/// What answers a request, and what to change in the response.
struct Reply {
    answer: Answer,
    /// Drop the body: a `HEAD` request answered by the `GET` route.
    head: bool,
    /// The header that selected the version.
    vary: Option<header::HeaderName>,
}

impl Reply {
    fn ready(res: Response) -> Self {
        Self { answer: Answer::Ready(res), head: false, vary: None }
    }
    fn handler(handler: BoxFuture<'static, Response>) -> Self {
        Self { answer: Answer::Handler(handler), head: false, vary: None }
    }
}

fn preflight(cors: BoxMiddleware, req: Request) -> Reply {
    Reply::handler(cors.handle(req, Box::new(|_| Box::pin(async { StatusCode::NO_CONTENT.into_response() }))))
}

/// Call the first route that has the method of the request.
fn answer(tables: &[&MethodTable], mut req: Request, values: Vec<(String, String)>) -> Reply {
    if let Some((table, cors)) = tables.iter().find_map(|t| Some((t, t.preflight(&req)?))) {
        table.describe(&mut req, values);
        return preflight(cors, req);
    }
    let method = req.method().clone();
    if let Some((table, ep)) = tables.iter().find_map(|t| Some((t, t.find(&method)?))) {
        table.describe(&mut req, values);
        return Reply::handler(ep(req));
    }
    if method == Method::HEAD {
        if let Some((table, ep)) = tables.iter().find_map(|t| Some((t, t.find(&Method::GET)?))) {
            table.describe(&mut req, values);
            return Reply { head: true, ..Reply::handler(ep(req)) };
        }
    }
    let allow = allow(tables);
    if method == Method::OPTIONS {
        let mut res = StatusCode::NO_CONTENT.into_response();
        if let Ok(v) = HeaderValue::from_str(&allow) {
            res.headers_mut().insert(header::ALLOW, v);
        }
        return Reply::ready(res);
    }
    let pattern = tables.first().map_or("", |t| &t.pattern);
    let mut err = Error::new(StatusCode::METHOD_NOT_ALLOWED, format!("Method {method} is not allowed for {pattern}. Allowed: {allow}"));
    if let Ok(v) = HeaderValue::from_str(&allow) {
        err = err.with_header(header::ALLOW, v);
    }
    Reply::ready(err.into_response())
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
        let mut left_out = None;
        for seg in pattern.split('/') {
            match route_rules::param(seg) {
                Some(p) => {
                    let k = p.name;
                    let given = params.iter().find(|(pk, _)| *pk == k).map(|(_, v)| *v);
                    if p.optional && given.is_none_or(str::is_empty) {
                        left_out = left_out.or(Some(k));
                        continue;
                    }
                    let v = given.ok_or_else(|| Error::internal(format!("Missing parameter `{k}` for route `{name}`")))?;
                    if let Some(before) = left_out {
                        return Err(Error::internal(format!("Route `{name}` has `{k}` but not `{before}`, which comes before it")));
                    }
                    out.push(
                        percent_encoding::utf8_percent_encode(v, percent_encoding::NON_ALPHANUMERIC)
                            .to_string(),
                    );
                }
                None => out.push(seg.to_string()),
            }
        }
        Ok(Some(out.join("/")).filter(|url| !url.is_empty()).unwrap_or_else(|| "/".into()))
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
        assert!(check_path("/archive/{year?}/{month?}").is_ok());
        assert!(check_path("/{lang?}/posts").unwrap_err().contains("only other optional parameters"));
        assert!(check_path("/files/{*path?}").unwrap_err().contains("cannot be optional"));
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

    #[test]
    fn url_for_leaves_out_optional_parameters() {
        let names = [("a", "/archive/{year?}/{month?}"), ("home", "/{lang?}")];
        let u = UrlFor { names: names.map(|(n, p)| (n.to_string(), p.to_string())).into() };
        assert_eq!(u.url("a", &[]).unwrap(), "/archive");
        assert_eq!(u.url("a", &[("year", "2027"), ("month", "")]).unwrap(), "/archive/2027");
        assert_eq!(u.url("a", &[("year", "2027"), ("month", "1")]).unwrap(), "/archive/2027/1");
        assert!(u.url("a", &[("month", "1")]).is_err());
        assert_eq!(u.url("home", &[]).unwrap(), "/");
    }
}
