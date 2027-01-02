//! [`Route`]: how an app lists its URLs, one line per route.
//!
//! ```
//! # use chyabrung_core::prelude::*;
//! async fn home() -> &'static str { "home" }
//! async fn show(Path(id): Path<u32>) -> String { format!("user {id}") }
//!
//! fn routes(route: &mut Route) {
//!     route.get("/", home).name("home");
//!     route.get("/users/{id}", show).name("users.show");
//!
//!     route.prefix("/admin").name("admin.").group(|route| {
//!         route.get("/", home).name("dashboard"); // GET /admin, named `admin.dashboard`
//!     });
//! }
//!
//! let app = App::new().routes(routes);
//! ```

use crate::handler::Handler;
use crate::live::{self, Live, LivePage};
use crate::middleware::{BoxMiddleware, Middleware};
use crate::openapi::RouteDoc;
use crate::route_rules::{params, ApiVersion, Notice, Rule, Version};
use crate::router::{join_path, Router};
use http::Method;
use std::sync::Arc;

/// The list of routes, passed to `routes(route: &mut Route)` functions.
///
/// Each method adds one route: `route.get("/posts", PostController::index)`.
/// Path parameters are written `{id}` and read with `Path(id)`; `{*rest}`
/// matches the rest of the path. `{page?}` at the end may be left out, and is
/// read with `Path(page): Path<Option<u32>>`. See the [module docs](self).
pub struct Route {
    pub(crate) router: Router,
}

impl std::fmt::Debug for Route {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.router.fmt(f)
    }
}

macro_rules! method_fns {
    ($($name:ident => $method:ident),*) => {
        $(
            #[doc = concat!("Add a `", stringify!($method), "` route.")]
            pub fn $name<H: Handler<T>, T: 'static>(&mut self, path: &str, handler: H) -> RouteOptions<'_> {
                self.add(Some(Method::$method), path, handler)
            }
        )*
    };
}

macro_rules! rule_fns {
    () => {
        /// The parameter must be a whole number: `.where_number("id")`.
        /// Another value does not match, so the next route that fits
        /// answers, or else a `404`.
        pub fn where_number(self, param: &str) -> Self {
            self.rule("where_number", param, Ok(Rule::Number))
        }

        /// The parameter may only have the letters `a` to `z` and `A` to `Z`.
        pub fn where_alpha(self, param: &str) -> Self {
            self.rule("where_alpha", param, Ok(Rule::Alpha))
        }

        /// The parameter may only have the letters `a` to `z`, `A` to `Z` and digits.
        pub fn where_alpha_numeric(self, param: &str) -> Self {
            self.rule("where_alpha_numeric", param, Ok(Rule::AlphaNumeric))
        }

        /// The parameter must be a UUID.
        pub fn where_uuid(self, param: &str) -> Self {
            self.rule("where_uuid", param, Ok(Rule::Uuid))
        }

        /// The parameter must be a ULID.
        pub fn where_ulid(self, param: &str) -> Self {
            self.rule("where_ulid", param, Ok(Rule::Ulid))
        }

        /// The parameter must be one of these values:
        /// `.where_in("status", ["open", "closed"])`.
        pub fn where_in<V: Into<String>>(self, param: &str, values: impl IntoIterator<Item = V>) -> Self {
            self.rule("where_in", param, Ok(Rule::In(values.into_iter().map(Into::into).collect())))
        }

        /// The whole parameter must match a regular expression:
        /// `.where_("slug", "[a-z0-9-]+")`.
        pub fn where_(self, param: &str, pattern: &str) -> Self {
            self.rule("where_", param, Rule::pattern(pattern))
        }
    };
}

impl Route {
    pub(crate) fn new(router: Router) -> Self {
        Self { router }
    }

    fn add<H: Handler<T>, T: 'static>(
        &mut self,
        method: Option<Method>,
        path: &str,
        handler: H,
    ) -> RouteOptions<'_> {
        let router = std::mem::take(&mut self.router);
        self.router = router.route(method, path, handler);
        let idx = self.router.len() - 1;
        RouteOptions {
            route: self,
            idx,
            actions: None,
        }
    }

    method_fns!(get => GET, post => POST, put => PUT, patch => PATCH, delete => DELETE, options => OPTIONS);

    /// Add a page that only shows a view: `route.view("/about", "about")`.
    pub fn view(&mut self, path: &str, name: &'static str) -> RouteOptions<'_> {
        self.get(path, move || async move { crate::view::view(name, ()) })
    }

    /// Add a live page made with `#[live]`: `route.live("/todos", TodoList)`.
    /// Its actions are sent to the same address, so `.middleware(...)`
    /// protects them too. See [`LivePage`].
    pub fn live<T: Live>(&mut self, path: &str, page: LivePage<T>) -> RouteOptions<'_> {
        let _ = page;
        self.post(path, live::page::update::<T>).doc(|d| d.hidden());
        let actions = Some(self.router.len() - 1);
        let mut options = self.get(path, live::page::open::<T>).doc(|d| d.hidden());
        options.actions = actions;
        options
    }

    /// Add a [`GraphQL`](crate::graphql::GraphQL) API:
    /// `route.graphql("/graphql", GraphQL::new(Query))`. Queries are sent with
    /// `POST`; `GET` opens subscriptions and, in development, a page to try
    /// queries on. `.middleware(...)` protects all of them.
    #[cfg(feature = "graphql")]
    pub fn graphql<Q, M, S>(&mut self, path: &str, api: crate::graphql::GraphQL<Q, M, S>) -> RouteOptions<'_>
    where
        Q: async_graphql::ObjectType + 'static,
        M: async_graphql::ObjectType + 'static,
        S: async_graphql::SubscriptionType + 'static,
    {
        let api = api.build();
        let page = api.clone();
        self.get(path, move |req: crate::Request| page.clone().get(req)).doc(|d| d.hidden());
        let actions = Some(self.router.len() - 1);
        let mut options = self.post(path, move |req: crate::Request| api.clone().post(req)).doc(|d| d.hidden());
        options.actions = actions;
        options
    }

    /// Add a route that answers every HTTP method.
    pub fn any<H: Handler<T>, T: 'static>(&mut self, path: &str, handler: H) -> RouteOptions<'_> {
        self.add(None, path, handler)
    }

    /// Add the standard routes of a `#[controller]` under `path`. Only the
    /// methods the controller has are added:
    ///
    /// | Method    | Route                    | Name            |
    /// |-----------|--------------------------|-----------------|
    /// | `index`   | `GET    /posts`          | `posts.index`   |
    /// | `create`  | `GET    /posts/create`   | `posts.create`  |
    /// | `store`   | `POST   /posts`          | `posts.store`   |
    /// | `show`    | `GET    /posts/{id}`     | `posts.show`    |
    /// | `edit`    | `GET    /posts/{id}/edit`| `posts.edit`    |
    /// | `update`  | `PUT/PATCH /posts/{id}`  | `posts.update`  |
    /// | `destroy` | `DELETE /posts/{id}`     | `posts.destroy` |
    ///
    /// ```ignore
    /// route.resource("/posts", PostController);
    /// route.resource("/posts", PostController).middleware(require_auth());
    /// ```
    pub fn resource<R: ResourceRoutes>(&mut self, path: &str, controller: R) -> ResourceOptions<'_> {
        let start = self.router.len();
        controller.routes(self, path);
        let end = self.router.len();
        ResourceOptions {
            route: self,
            start,
            end,
        }
    }

    /// Add one resource action (code generated by `#[controller]` calls this).
    #[doc(hidden)]
    pub fn resource_action<H: Handler<T>, T: 'static>(
        &mut self,
        path: &str,
        action: &str,
        handler: H,
    ) {
        // `/posts/{post}/comments` → `posts.comments`
        let base: Vec<&str> = path
            .split('/')
            .filter(|s| !s.is_empty() && !s.starts_with('{'))
            .collect();
        let name = format!("{}.{action}", base.join("."));
        let item = join_path(path, "{id}");
        let (methods, at): (&[Method], String) = match action {
            "index" => (&[Method::GET], path.to_string()),
            "create" => (&[Method::GET], join_path(path, "create")),
            "store" => (&[Method::POST], path.to_string()),
            "show" => (&[Method::GET], item),
            "edit" => (&[Method::GET], join_path(&item, "edit")),
            "update" => (&[Method::PUT, Method::PATCH], item),
            "destroy" => (&[Method::DELETE], item),
            other => {
                self.router
                    .error(format!("`{other}` is not a resource action"));
                return;
            }
        };
        for (i, m) in methods.iter().enumerate() {
            let r = self.add(Some(m.clone()), &at, handler.clone());
            // Only one route can carry the name; the PATCH twin of `update` stays unnamed.
            if i == 0 {
                r.name(name.clone());
            }
        }
    }

    /// Start a group of routes under a URL prefix: `route.prefix("/admin").group(|route| ...)`.
    pub fn prefix(&mut self, prefix: &str) -> Group<'_> {
        Group::new(self).prefix(prefix)
    }

    /// Start a group of routes that share middleware:
    /// `route.middleware(require_auth()).group(|route| ...)`.
    pub fn middleware<M: Middleware>(&mut self, m: M) -> Group<'_> {
        Group::new(self).middleware(m)
    }

    /// Start a group whose route names all begin with `prefix`:
    /// `route.name("admin.").group(|route| ...)`.
    pub fn name(&mut self, prefix: &str) -> Group<'_> {
        Group::new(self).name(prefix)
    }

    /// Start a group with one version of an API, under `/v1`:
    /// `route.version("1").group(v1::routes)`. Names in the group begin with
    /// `v1.`, and handlers can ask for the [`ApiVersion`](crate::ApiVersion).
    ///
    /// ```
    /// # use chyabrung_core::prelude::*;
    /// # async fn old() -> &'static str { "old" }
    /// # async fn new() -> &'static str { "new" }
    /// # fn routes(route: &mut Route) {
    /// route.version("1").deprecated("2027-01-01").sunset("2027-12-31").group(|route| {
    ///     route.get("/posts", old); // GET /v1/posts
    /// });
    /// route.version("2").group(|route| {
    ///     route.get("/posts", new); // GET /v2/posts
    /// });
    /// # }
    /// # App::bare().routes(routes).into_service().unwrap();
    /// ```
    pub fn version(&mut self, version: impl std::fmt::Display) -> Group<'_> {
        Group::new(self).version(version)
    }

    /// Add the controllers that name their address with
    /// `#[controller(resource = "/posts")]`: `route.controllers(controllers!())`.
    pub fn controllers(&mut self, controllers: impl FnOnce(&mut Route)) {
        controllers(self);
    }

    /// The handler for URLs that match no route (default: a JSON `404`).
    pub fn fallback<H: Handler<T>, T: 'static>(&mut self, handler: H) {
        let router = std::mem::take(&mut self.router);
        self.router = router.fallback(handler);
    }
}

/// Options for the route just added: `.name(...)`, `.middleware(...)`,
/// `.where_number(...)`, `.doc(...)`.
pub struct RouteOptions<'a> {
    route: &'a mut Route,
    idx: usize,
    /// The route with the actions of a live page.
    actions: Option<usize>,
}

impl RouteOptions<'_> {
    rule_fns!();

    fn rule(self, method: &str, param: &str, rule: std::result::Result<Rule, String>) -> Self {
        let router = &mut self.route.router;
        let rule = match rule {
            Ok(rule) => rule,
            Err(e) => {
                router.error(format!("`{}`: {e}", router.path_at(self.idx)));
                return self;
            }
        };
        for idx in self.actions.into_iter().chain([self.idx]) {
            if !router.rule_at(idx, param, rule.clone()) {
                router.error(no_param(router.path_at(idx), method, param));
                break;
            }
        }
        self
    }

    /// Tell clients that this route is old, since a day: adds the
    /// `Deprecation` header, and marks it in the API docs.
    /// `.deprecated("2027-01-01")`
    pub fn deprecated(self, since: &str) -> Self {
        self.notice(Notice::deprecated(since)).doc(RouteDoc::deprecated)
    }

    /// Tell clients which day this route stops working: adds the `Sunset`
    /// header. `.sunset("2027-12-31")`
    pub fn sunset(self, day: &str) -> Self {
        self.notice(Notice::sunset(day))
    }

    fn notice(self, notice: std::result::Result<Notice, String>) -> Self {
        match notice {
            Ok(notice) => self.middleware(notice),
            Err(e) => {
                let router = &mut self.route.router;
                router.error(format!("`{}`: {e}", router.path_at(self.idx)));
                self
            }
        }
    }

    /// Name the route, so links can be built with [`UrlFor`](crate::UrlFor).
    pub fn name(self, name: impl Into<String>) -> Self {
        self.route.router.name_at(self.idx, name.into());
        self
    }

    /// Run middleware for this route only.
    pub fn middleware<M: Middleware>(self, m: M) -> Self {
        let m: BoxMiddleware = Arc::new(m);
        if let Some(actions) = self.actions {
            self.route.router.middleware_at(actions, m.clone());
        }
        self.route.router.middleware_at(self.idx, m);
        self
    }

    /// Leave out middleware of the group this route is in:
    /// `route.get("/status", status).without_middleware::<Throttle>()`.
    pub fn without_middleware<M: Middleware>(self) -> Self {
        for idx in self.actions.into_iter().chain([self.idx]) {
            self.route
                .router
                .without_middleware_at(idx, std::any::TypeId::of::<M>());
        }
        self
    }

    /// Change how the route appears in the API docs.
    pub fn doc(self, f: impl FnOnce(RouteDoc) -> RouteDoc) -> Self {
        self.route.router.doc_at(self.idx, f);
        self
    }
}

/// Options for the routes added by [`Route::resource`].
pub struct ResourceOptions<'a> {
    route: &'a mut Route,
    start: usize,
    end: usize,
}

impl ResourceOptions<'_> {
    rule_fns!();

    fn rule(self, method: &str, param: &str, rule: std::result::Result<Rule, String>) -> Self {
        let router = &mut self.route.router;
        match rule {
            Ok(rule) => {
                let mut found = false;
                for idx in self.start..self.end {
                    found |= router.rule_at(idx, param, rule.clone());
                }
                if !found {
                    router.error(no_param(router.path_at(self.start), method, param));
                }
            }
            Err(e) => router.error(format!("`{}`: {e}", router.path_at(self.start))),
        }
        self
    }

    /// Run middleware for every route of the resource.
    pub fn middleware<M: Middleware>(self, m: M) -> Self {
        let m: BoxMiddleware = Arc::new(m);
        for idx in self.start..self.end {
            self.route.router.middleware_at(idx, m.clone());
        }
        self
    }
}

/// A group being set up: add `.prefix`, `.middleware` and `.name`, then
/// list its routes with `.group(|route| ...)`.
pub struct Group<'a> {
    route: &'a mut Route,
    prefix: String,
    middleware: Vec<BoxMiddleware>,
    name: String,
    rules: Vec<(String, String, Rule)>,
    version: Option<GroupVersion>,
    by_header: Option<String>,
    default_version: bool,
    deprecated: bool,
    /// The `Deprecation` and `Sunset` headers.
    notices: Vec<BoxMiddleware>,
    errors: Vec<String>,
}

struct GroupVersion {
    id: String,
    /// How much of the prefix comes before `/v1`.
    at: usize,
}

impl<'a> Group<'a> {
    fn new(route: &'a mut Route) -> Self {
        Self {
            route,
            prefix: String::new(),
            middleware: Vec::new(),
            name: String::new(),
            rules: Vec::new(),
            version: None,
            by_header: None,
            default_version: false,
            deprecated: false,
            notices: Vec::new(),
            errors: Vec::new(),
        }
    }

    rule_fns!();

    fn rule(mut self, method: &str, param: &str, rule: std::result::Result<Rule, String>) -> Self {
        match rule {
            Ok(rule) => self.rules.push((method.to_string(), param.to_string(), rule)),
            Err(e) => self.errors.push(e),
        }
        self
    }

    /// Make this group one version of an API, under `/v1`. See [`Route::version`].
    pub fn version(mut self, version: impl std::fmt::Display) -> Self {
        if self.version.is_some() {
            self.errors.push("a group has one `.version(...)`; start another group for the next one".into());
            return self;
        }
        match Version::clean(&version.to_string()) {
            Ok(id) => {
                self.name.push_str(&format!("v{id}."));
                self.version = Some(GroupVersion { id, at: self.prefix.trim_end_matches('/').len() });
            }
            Err(e) => self.errors.push(e),
        }
        self
    }

    /// Choose the version with a header instead of `/v1` in the address:
    /// `route.version("1").by_header("X-Api-Version")`. A request without the
    /// header gets the version with [`default_version`](Self::default_version).
    pub fn by_header(mut self, header: &str) -> Self {
        self.by_header = Some(header.to_string());
        self
    }

    /// The version for requests that do not send the header of
    /// [`by_header`](Self::by_header). Without one, they get a `400`.
    pub fn default_version(mut self) -> Self {
        self.default_version = true;
        self
    }

    /// Tell clients that these routes are old, since a day: adds the
    /// `Deprecation` header, and marks them in the API docs.
    /// `route.version("1").deprecated("2027-01-01")`
    pub fn deprecated(mut self, since: &str) -> Self {
        self.deprecated = true;
        self.notice(Notice::deprecated(since))
    }

    /// Tell clients which day these routes stop working: adds the `Sunset`
    /// header. They keep answering until you remove them.
    pub fn sunset(self, day: &str) -> Self {
        self.notice(Notice::sunset(day))
    }

    fn notice(mut self, notice: std::result::Result<Notice, String>) -> Self {
        match notice {
            Ok(notice) => self.notices.push(Arc::new(notice)),
            Err(e) => self.errors.push(e),
        }
        self
    }

    /// Put `prefix` in front of every URL in the group.
    pub fn prefix(mut self, prefix: &str) -> Self {
        self.prefix = join_path(&self.prefix, prefix);
        self
    }

    /// Run middleware for every route in the group (first added runs first).
    pub fn middleware<M: Middleware>(mut self, m: M) -> Self {
        self.middleware.push(Arc::new(m));
        self
    }

    /// Put `prefix` in front of every route name in the group (e.g. `"admin."`).
    pub fn name(mut self, prefix: &str) -> Self {
        self.name.push_str(prefix);
        self
    }

    /// List the group's routes. Pass a closure, or a `routes` function from
    /// another file: `route.prefix("/api").group(api::routes)`.
    pub fn group(mut self, f: impl FnOnce(&mut Route)) {
        let version = self.finish_version();
        let mut parent = std::mem::take(&mut self.route.router);
        for e in self.errors {
            parent.error(e);
        }
        let mut child = Route::new(Router::with_prefix(&join_path(
            parent.prefix(),
            &self.prefix,
        )));
        f(&mut child);
        let mut child = child.router;
        // Outermost, so an answer of other middleware carries them too.
        for m in self.notices.into_iter().chain(self.middleware) {
            child.push_middleware(m);
        }
        for (method, param, rule) in &self.rules {
            if !child.rule_for_all(param, rule) {
                child.error(no_param(&join_path(parent.prefix(), &self.prefix), method, param));
            }
        }
        if let Some(version) = version {
            child.version_for_all(&version);
        }
        if self.deprecated {
            child.deprecate_all();
        }
        child.prefix_names(&self.name);
        self.route.router = parent.absorb(child, false);
    }

    /// Put `/v1` into the prefix, or read the header that replaces it.
    fn finish_version(&mut self) -> Option<Version> {
        let Some(version) = self.version.take() else {
            if self.by_header.is_some() || self.default_version {
                self.errors.push("`.by_header(...)` and `.default_version()` need a version: `route.version(\"1\").by_header(\"X-Api-Version\")`".into());
            }
            return None;
        };
        let header = match &self.by_header {
            Some(name) => match http::HeaderName::from_bytes(name.as_bytes()) {
                Ok(header) => Some(header),
                Err(_) => {
                    self.errors.push(format!("`{name}` is not a header name; use one like `X-Api-Version`"));
                    return None;
                }
            },
            None => {
                if self.default_version {
                    self.errors.push("`.default_version()` is for versions with `.by_header(...)`; an address like `/v1` always names its version".into());
                }
                self.prefix.insert_str(version.at, &format!("/v{}", version.id));
                None
            }
        };
        Some(Version { id: ApiVersion(version.id.into()), header, default: self.default_version })
    }
}

/// `.where_number("idd")` on a path with `{id}`.
fn no_param(path: &str, method: &str, param: &str) -> String {
    let known: Vec<String> = params(path).map(|p| format!("`{{{}}}`", p.name)).collect();
    let hint = if known.is_empty() { String::new() } else { format!("; it has {}", known.join(" and ")) };
    format!("`{path}`: `.{method}(\"{param}\")` needs a parameter `{{{param}}}` in the path{hint}")
}

/// A controller whose standard methods (`index`, `store`, `show`, ...) can be
/// added with [`Route::resource`]. `#[controller]` implements it.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be used with `route.resource(...)`",
    label = "needs `#[controller]` with an `index`, `create`, `store`, `show`, `edit`, `update` or `destroy` method",
    note = "route other methods one by one: `route.get(\"/path\", {Self}::method)`"
)]
pub trait ResourceRoutes {
    /// Add the controller's routes under `path`.
    fn routes(self, route: &mut Route, path: &str);
}
