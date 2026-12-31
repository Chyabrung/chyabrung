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
use crate::router::{join_path, Router};
use http::Method;
use std::sync::Arc;

/// The list of routes, passed to `routes(route: &mut Route)` functions.
///
/// Each method adds one route: `route.get("/posts", PostController::index)`.
/// Path parameters are written `{id}` and read with `Path(id)`; `{*rest}`
/// matches the rest of the path. See the [module docs](self).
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

    /// The handler for URLs that match no route (default: a JSON `404`).
    pub fn fallback<H: Handler<T>, T: 'static>(&mut self, handler: H) {
        let router = std::mem::take(&mut self.router);
        self.router = router.fallback(handler);
    }
}

/// Options for the route just added: `.name(...)`, `.middleware(...)`, `.doc(...)`.
pub struct RouteOptions<'a> {
    route: &'a mut Route,
    idx: usize,
    /// The route with the actions of a live page.
    actions: Option<usize>,
}

impl RouteOptions<'_> {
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
}

impl<'a> Group<'a> {
    fn new(route: &'a mut Route) -> Self {
        Self {
            route,
            prefix: String::new(),
            middleware: Vec::new(),
            name: String::new(),
        }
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
    pub fn group(self, f: impl FnOnce(&mut Route)) {
        let parent = std::mem::take(&mut self.route.router);
        let mut child = Route::new(Router::with_prefix(&join_path(
            parent.prefix(),
            &self.prefix,
        )));
        f(&mut child);
        let mut child = child.router;
        for m in self.middleware {
            child.push_middleware(m);
        }
        child.prefix_names(&self.name);
        self.route.router = parent.absorb(child, false);
    }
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
