//! The [`App`] builder and the HTTP/1.1 + HTTP/2 server.

use crate::body::Body;
use crate::config::{self, Config};
use crate::error::{Error, ErrorReport, Result};
use crate::extract::{AppContext, StateMap};
use crate::handler::Endpoint;
use crate::middleware::{wrap, BoxMiddleware, Middleware};
use crate::request::{ConnectInfo, Request, DEFAULT_BODY_LIMIT};
use crate::response::{Html, IntoResponse, Response};
use crate::route::Route;
use crate::router::{CompiledRouter, Router};
use crate::write_timeout::WriteTimeout;
use futures_util::future::BoxFuture;
use http::Method;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto;
use hyper_util::server::graceful::GracefulShutdown;
use std::convert::Infallible;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;

/// The application builder.
///
/// ```no_run
/// use chyabrung_core::prelude::*;
///
/// async fn home() -> &'static str { "Hello from Chyabrung" }
///
/// #[tokio::main]
/// async fn main() {
///     App::new()
///         .middleware(logger())
///         .routes(|route| {
///             route.get("/", home);
///             route.prefix("/api").group(|route| {
///                 route.get("/ping", || async { "pong" });
///             });
///         })
///         .listen("0.0.0.0:2007")
///         .await;
/// }
/// ```
pub struct App {
    router: Router,
    static_dirs: Vec<(String, PathBuf)>,
    mounted_files: Vec<(String, crate::static_files::FileFinder)>,
    settings: crate::optimize::Settings,
    global: Vec<BoxMiddleware>,
    state: StateMap,
    body_limit: usize,
    shutdown_timeout: Duration,
    header_read_timeout: Duration,
    body_read_timeout: Duration,
    write_timeout: Duration,
    max_connections: usize,
    openapi: Option<crate::openapi::OpenApi>,
    maintenance: Option<crate::maintenance::Maintenance>,
    views: Option<crate::view::Views>,
    lang: Option<crate::lang::Lang>,
    health: Vec<crate::health::Check>,
    on_serve: Vec<OnServe>,
    on_listen: Vec<OnServe>,
    plugins: crate::plugin::Plugins,
}

/// Starts something that runs next to the server until the signal is `true`.
type OnServe = Box<
    dyn FnOnce(AppService, tokio::sync::watch::Receiver<bool>) -> Result<BoxFuture<'static, ()>>
        + Send,
>;

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for App {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("App").field("router", &self.router).finish_non_exhaustive()
    }
}

impl App {
    /// Create an app. Loads `.env`, installs the default log subscriber and
    /// honours maintenance mode (`chy down` / `chy up`, see [`App::maintenance`]).
    pub fn new() -> Self {
        config::load_dotenv();
        crate::logging::init();
        Self { maintenance: Some(crate::maintenance::Maintenance::new()), ..Self::bare() }
    }

    /// Create an app without touching `.env` or logging (useful in tests).
    pub fn bare() -> Self {
        Self {
            router: Router::new(),
            static_dirs: Vec::new(),
            mounted_files: Vec::new(),
            settings: crate::optimize::Settings::default(),
            global: Vec::new(),
            state: StateMap::new(),
            body_limit: DEFAULT_BODY_LIMIT,
            shutdown_timeout: Duration::from_secs(30),
            header_read_timeout: Duration::from_secs(30),
            body_read_timeout: Duration::from_secs(30),
            write_timeout: Duration::from_secs(30),
            max_connections: DEFAULT_MAX_CONNECTIONS,
            openapi: None,
            maintenance: None,
            views: None,
            lang: None,
            health: Vec::new(),
            on_serve: Vec::new(),
            on_listen: Vec::new(),
            plugins: crate::plugin::Plugins::default(),
        }
    }

    /// Register shared state, readable with the [`State`](crate::State) extractor.
    pub fn state<T: Send + Sync + 'static>(mut self, value: T) -> Self {
        self.state.insert(value);
        self
    }

    /// Register a loaded [`Config`] as state (`State<Config>`).
    pub fn config(self, config: Config) -> Self {
        self.state(config)
    }

    /// Add global middleware. Runs for every request (including 404s), in
    /// the order added: the first added is the outermost.
    pub fn middleware<M: Middleware>(mut self, m: M) -> Self {
        self.global.push(Arc::new(m));
        self
    }

    /// Add routes. Pass a closure or a `routes(route: &mut Route)` function:
    ///
    /// ```
    /// # use chyabrung_core::prelude::*;
    /// fn routes(route: &mut Route) {
    ///     route.get("/", || async { "home" });
    /// }
    /// let app = App::new().routes(routes);
    /// ```
    pub fn routes(mut self, f: impl FnOnce(&mut Route)) -> Self {
        let mut route = Route::new(std::mem::take(&mut self.router));
        f(&mut route);
        self.router = route.router;
        self
    }

    /// Add a plugin: a part of an app in a crate of its own. See
    /// [`crate::plugin`]. The same plugin twice stops the app from starting.
    ///
    /// ```
    /// # use chyabrung_core::prelude::*;
    /// # struct Reports;
    /// # impl Plugin for Reports {
    /// #     fn name(&self) -> &'static str { "reports" }
    /// #     fn setup(self, app: App) -> App { app }
    /// # }
    /// App::new().plugin(Reports);
    /// ```
    pub fn plugin(mut self, plugin: impl crate::plugin::Plugin) -> Self {
        if self.plugins.add(&plugin) {
            plugin.setup(self)
        } else {
            self
        }
    }

    /// Configure maintenance mode (on by default with [`App::new`]): who gets
    /// through while the app is down, which paths stay up, the page shown.
    /// See [`crate::maintenance`].
    ///
    /// ```no_run
    /// # use chyabrung_core::prelude::*;
    /// # use chyabrung_core::maintenance::Maintenance;
    /// App::new().maintenance(Maintenance::new().except("/health").allow(|req| req.client_ip().is_some_and(|ip| ip.is_loopback())));
    /// ```
    pub fn maintenance(mut self, config: crate::maintenance::Maintenance) -> Self {
        self.maintenance = Some(config);
        self
    }

    /// Ignore maintenance mode.
    pub fn without_maintenance(mut self) -> Self {
        self.maintenance = None;
        self
    }

    /// Add a check to the built-in health endpoint, `GET /_chy/health`. The
    /// app counts as healthy while every check returns `Ok`. `chy deploy`
    /// only sends visitors to a new version that is healthy. See [`crate::health`].
    ///
    /// ```no_run
    /// # use chyabrung_core::prelude::*;
    /// App::new().health_check("search", || async { Ok(()) });
    /// ```
    pub fn health_check<F, Fut>(mut self, name: &str, check: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.health.push(crate::health::Check::new(name, check));
        self
    }

    /// Run something next to the server, until its signal becomes `true`
    /// (used by the scheduler). An error stops the app from starting.
    #[doc(hidden)]
    pub fn on_serve(
        mut self,
        start: impl FnOnce(AppService, tokio::sync::watch::Receiver<bool>) -> Result<BoxFuture<'static, ()>>
            + Send
            + 'static,
    ) -> Self {
        self.on_serve.push(Box::new(start));
        self
    }

    /// Like [`App::on_serve`], but only when the server really starts, not
    /// for `chy schedule:list` and `chy schedule:run`.
    #[doc(hidden)]
    pub fn on_listen(
        mut self,
        start: impl FnOnce(AppService, tokio::sync::watch::Receiver<bool>) -> Result<BoxFuture<'static, ()>>
            + Send
            + 'static,
    ) -> Self {
        self.on_listen.push(Box::new(start));
        self
    }

    /// Generate an OpenAPI 3.1 spec from the app's routes and serve it at
    /// `/openapi.json`, with Swagger UI at `/docs`. See [`crate::openapi`].
    ///
    /// The spec is built once, when the app starts, from every route
    /// registered by then (the call can go anywhere in the builder chain).
    /// Both are served in development and testing only, unless
    /// [`OpenApi::public`](crate::openapi::OpenApi::public) is set.
    pub fn openapi(mut self, config: crate::openapi::OpenApi) -> Self {
        self.openapi = Some(config);
        self
    }

    /// The OpenAPI spec of the app's routes as they are now (without serving it).
    pub fn openapi_spec(&self, config: &crate::openapi::OpenApi) -> serde_json::Value {
        config.build(self.router.documented_routes())
    }

    /// Send responses uncompressed, for example when a proxy in front of the
    /// app compresses them. One response opts out with
    /// `Cache-Control: no-transform`.
    pub fn without_compression(mut self) -> Self {
        self.settings.compression = false;
        self
    }

    /// Don't add an `ETag` to `GET` responses. One response opts out with
    /// `Cache-Control: no-store`.
    pub fn without_etags(mut self) -> Self {
        self.settings.etags = false;
        self
    }

    /// Serve files from `dir` under the URL `prefix` (e.g. `/assets`).
    pub fn static_files(mut self, prefix: &str, dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        self.static_dirs.push((crate::router::join_path(prefix, ""), dir.clone()));
        self.router = crate::static_files::register(self.router, prefix, dir);
        self
    }

    /// Answer every path under `prefix` that no route matches (advanced; see
    /// [`Router::mount`]).
    pub fn mount(mut self, prefix: &str, endpoint: Endpoint) -> Self {
        self.router = self.router.mount(prefix, endpoint);
        self
    }

    /// Say where the files of a [`mount`](Self::mount) are on this machine, so
    /// `image()` can show them in several sizes. `find` gets the path after
    /// `prefix`. Only for files that anyone may see (advanced).
    pub fn mounted_files(mut self, prefix: &str, find: impl Fn(&str) -> Option<PathBuf> + Send + Sync + 'static) -> Self {
        self.mounted_files.push((crate::router::join_path(prefix, ""), Arc::new(find)));
        self
    }

    /// Set up the views folder: shared values, filters, functions. Not needed
    /// for plain views in `views/`. See [`Views`](crate::Views).
    pub fn views(mut self, views: crate::view::Views) -> Self {
        self.views = Some(views);
        self
    }

    /// Choose the folder of the language files, or the default language, in
    /// code. Not needed for files in `lang/`. See [`crate::lang`].
    pub fn lang(mut self, lang: crate::lang::Lang) -> Self {
        self.lang = Some(lang);
        self
    }

    /// Register a raw endpoint (advanced).
    pub fn endpoint(mut self, method: Option<Method>, path: &str, endpoint: Endpoint) -> Self {
        self.router = self.router.endpoint(method, path, endpoint);
        self
    }

    /// Modify the router directly (used by extensions such as the UI crate).
    pub fn with_router(mut self, f: impl FnOnce(Router) -> Router) -> Self {
        self.router = f(self.router);
        self
    }

    /// Maximum request body size for buffering extractors (default 2 MiB).
    pub fn body_limit(mut self, bytes: usize) -> Self {
        self.body_limit = bytes;
        self
    }

    /// How long to wait for in-flight requests on shutdown (default 30 s).
    pub fn shutdown_timeout(mut self, d: Duration) -> Self {
        self.shutdown_timeout = d;
        self
    }

    /// How long a client may take to send a request's headers before the
    /// connection is closed (default 30 s). Protects against slowloris attacks.
    pub fn header_read_timeout(mut self, d: Duration) -> Self {
        self.header_read_timeout = d;
        self
    }

    /// How long a client may pause while it sends a request body (default
    /// 30 seconds). Slow uploads are fine as long as something arrives.
    pub fn body_read_timeout(mut self, d: Duration) -> Self {
        self.body_read_timeout = d;
        self
    }

    /// How long a client may take nothing of an answer that waits for it
    /// before the connection is closed (default 30 seconds). Slow downloads
    /// are fine as long as something gets through.
    pub fn write_timeout(mut self, d: Duration) -> Self {
        self.write_timeout = d;
        self
    }

    /// The most connections served at once (default 10 000). Further
    /// connections wait in the operating system's queue until one closes,
    /// so a flood of connections cannot use up the server's file handles.
    pub fn max_connections(mut self, n: usize) -> Self {
        self.max_connections = n.max(1);
        self
    }

    /// Every route with its method, path, name and middleware (outermost
    /// first), including the OpenAPI endpoints. This is what `chy routes` prints.
    pub fn route_table(&self) -> Vec<crate::router::RouteInfo> {
        let global = crate::middleware::chain_names(&self.global);
        let mut rows = self.router.route_table(&global);
        if let Some(cfg) = self.openapi.as_ref().filter(|c| c.is_served()) {
            for (path, name) in [(cfg.spec_url(), "openapi.spec"), (cfg.docs_url(), "openapi.docs")] {
                rows.push(crate::router::RouteInfo {
                    method: "GET".into(),
                    path: path.to_string(),
                    name: Some(name.into()),
                    middleware: global.clone(),
                    version_header: None,
                    handler: None,
                });
            }
        }
        rows
    }

    /// Access to the state map (e.g. to read registered state before serving).
    pub fn state_map(&self) -> &StateMap {
        &self.state
    }

    /// Compile the app into a cloneable service that handles requests in-process.
    pub fn into_service(mut self) -> Result<AppService> {
        let plugin_views = std::mem::take(&mut self.plugins).finish()?;
        // The static files would win, without the checks of the disk.
        if let Some((prefix, _)) = self.static_dirs.iter().find(|(prefix, _)| self.router.has_mount(prefix)) {
            return Err(Error::internal(format!(
                "`{prefix}` is served twice: by a disk of `.storage(..)` and by `.static_files(\"{prefix}\", ..)`. Remove the `.static_files` line"
            )));
        }
        if let Some(cfg) = self.openapi.take().filter(|c| c.is_served()) {
            let spec = Arc::new(cfg.build(self.router.documented_routes()));
            let page = Arc::new(cfg.docs_html());
            let spec_ep: Endpoint = Arc::new(move |_req| {
                let spec = spec.clone();
                Box::pin(async move { crate::response::Json((*spec).clone()).into_response() })
            });
            let page_ep: Endpoint = Arc::new(move |_req| {
                let page = page.clone();
                Box::pin(async move { Html((*page).clone()).into_response() })
            });
            self.router = std::mem::take(&mut self.router)
                .endpoint(Some(Method::GET), cfg.spec_url(), spec_ep)
                .endpoint(Some(Method::GET), cfg.docs_url(), page_ep);
        }
        let lang = match self.lang.take() {
            Some(lang) => {
                crate::lang::install(&lang);
                lang
            }
            None => crate::lang::Lang::default(),
        };
        lang.load()?;
        let has_views = self.views.is_some() || !plugin_views.is_empty();
        let views = self.views.take().unwrap_or_default().with_plugins(plugin_views);
        let has_views = has_views || views.dir().is_dir();
        if has_views {
            let script: Endpoint = Arc::new(|_| Box::pin(async { crate::navigation::browser_js() }));
            let router = std::mem::take(&mut self.router).endpoint(Some(Method::GET), crate::navigation::BROWSER_JS_PATH, script);
            let worker: Endpoint = Arc::new(|_| Box::pin(async { crate::navigation::worker_js() }));
            let offline: Endpoint = Arc::new(|_| Box::pin(async { crate::navigation::offline_page() }));
            let router = router
                .endpoint(Some(Method::GET), crate::navigation::WORKER_JS_PATH, worker)
                .endpoint(Some(Method::GET), crate::navigation::OFFLINE_PATH, offline);
            #[cfg(feature = "images")]
            let router = router.endpoint(Some(Method::GET), crate::images::ROUTE, Arc::new(|req| Box::pin(crate::images::serve(req))));
            let router = crate::static_files::register(router, crate::rust_script::URL, crate::rust_script::OUT_DIR.into());
            self.router = crate::static_files::register_named_by_content(router, crate::react::URL, crate::react::OUT_DIR.into());
            self.global.push(Arc::new(crate::navigation::redirects_for_navigation));
        }
        let mut extra = self.router.take_middleware();
        let compiled = Arc::new(self.router.compile()?);
        let names = compiled.names.clone();
        let dispatch: Endpoint = {
            let compiled = compiled.clone();
            Arc::new(move |req| {
                let c = compiled.clone();
                Box::pin(async move { c.dispatch(req).await })
            })
        };
        // Innermost, so global middleware (logging, `authenticate()`) has run.
        let maintenance = self.maintenance.is_some();
        let dispatch = match self.maintenance {
            Some(m) => m.wrap(dispatch),
            None => dispatch,
        };
        let mut chain = self.global;
        chain.append(&mut extra);
        let direct = (chain.is_empty() && !maintenance).then(|| compiled.clone());
        Ok(AppService {
            inner: Arc::new(Inner {
                direct,
                has_views,
                health: crate::health::Health::new(self.health),
                endpoint: wrap(chain, dispatch),
                ctx: Arc::new(AppContext { state: self.state, body_limit: self.body_limit, names, views, lang, router: compiled, static_dirs: self.static_dirs, mounted_files: self.mounted_files, settings: self.settings }),
                shutdown_timeout: self.shutdown_timeout,
                header_read_timeout: self.header_read_timeout,
                body_read_timeout: self.body_read_timeout,
                write_timeout: self.write_timeout,
                max_connections: self.max_connections,
            }),
        })
    }

    /// Bind and serve until Ctrl-C / SIGTERM, then shut down gracefully.
    ///
    /// On startup failure (e.g. the port is taken) the error is logged and
    /// the process exits with status 1. Use [`App::try_listen`] to handle
    /// errors yourself.
    pub async fn listen(self, addr: &str) {
        if let Err(e) = self.try_listen(addr).await {
            tracing::error!("{}", e.message());
            eprintln!("chyabrung: {}", e.message());
            std::process::exit(1);
        }
    }

    /// Bind and serve, returning startup errors.
    pub async fn try_listen(mut self, addr: &str) -> Result<()> {
        if std::env::var_os("CHY_ROUTES").is_some() {
            self.print_routes_and_exit();
        }
        if std::env::var_os("CHY_CHECK").is_some() {
            let report = self.check(std::path::Path::new("src"))?;
            println!("{}{}", crate::check::CHECK_MARKER, serde_json::to_string(&report).unwrap_or_default());
            std::process::exit(0);
        }
        if std::env::var_os("CHY_MIGRATE").is_some() {
            // `chy db:migrate` starts the app so `migrator().run(&db)` can run Rust
            // migrations; reaching the server means main never called it.
            let call = match std::env::var_os("CHY_TENANTS") {
                Some(_) => "`chy db:migrate --tenants` needs src/main.rs to call `tenants.migrate(&migrator).await`",
                None => "`chy db:migrate` needs src/main.rs to call `migrator().run(&db).await`",
            };
            eprintln!("chyabrung: {call} before starting the server");
            std::process::exit(1);
        }
        let on_serve = std::mem::take(&mut self.on_serve);
        let on_listen = std::mem::take(&mut self.on_listen);
        let service = self.into_service()?;
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let mut beside = Vec::new();
        for start in on_serve {
            beside.push(start(service.clone(), stopped.clone())?);
        }
        if std::env::var_os("CHY_SCHEDULE").is_some() {
            // `chy schedule:list` and `chy schedule:run`: no server.
            if beside.is_empty() {
                eprintln!("chyabrung: this app has no schedule: make one with `chy make:schedule`");
                std::process::exit(1);
            }
            futures_util::future::join_all(beside).await;
            std::process::exit(0);
        }
        for start in on_listen {
            beside.push(start(service.clone(), stopped.clone())?);
        }
        exit_with_dev_parent();
        let listener = TcpListener::bind(addr)
            .await
            .map_err(|e| {
                let hint = if e.kind() == std::io::ErrorKind::AddrInUse {
                    " (another app, perhaps an older `chy dev`, is using this port: stop it, or set APP_PORT to another port)"
                } else {
                    ""
                };
                Error::internal(format!("Failed to bind {addr}: {e}{hint}")).with_source(e)
            })?;
        let timeout = service.inner.shutdown_timeout;
        let beside: Vec<_> = beside.into_iter().map(tokio::spawn).collect();
        let signal = async move {
            shutdown_signal().await;
            let _ = stop.send(true);
        };
        let served = serve(listener, service, signal).await;
        if tokio::time::timeout(timeout, futures_util::future::join_all(beside))
            .await
            .is_err()
        {
            tracing::warn!("timed out waiting for scheduled tasks to finish");
        }
        served
    }

    /// Serve on `APP_HOST`:`APP_PORT` (or `[app] host/port` in `chyabrung.toml`),
    /// defaulting to `127.0.0.1:2007`.
    pub async fn serve(self) {
        let cfg = self.state.get::<Config>().cloned().or_else(|| Config::load().ok()).unwrap_or_default();
        let host: String = cfg.get_or("app.host", "127.0.0.1".to_string());
        let port: u16 = cfg.get_or("app.port", 2007);
        self.listen(&format!("{host}:{port}")).await
    }
}

impl App {
    /// Used by `chy check`: mistakes in the views and their names in the Rust files below `src`.
    pub(crate) fn check(self, src: &std::path::Path) -> Result<crate::check::Report> {
        let app = self.into_service()?;
        Ok(crate::check::check(&app.inner.ctx.views, app.inner.ctx.urls(), src))
    }

    /// Used by `chy routes`: print the route table as one JSON line and exit.
    fn print_routes_and_exit(&self) -> ! {
        let json = serde_json::to_string(&self.route_table()).unwrap_or_else(|_| "[]".into());
        println!("{ROUTES_MARKER}{json}");
        std::process::exit(0);
    }
}

/// Prefix of the line `chy routes` looks for in the app's output.
pub const ROUTES_MARKER: &str = "CHY_ROUTES_JSON:";

/// Under `chy dev`, stop when `chy` stops, however it ends (Ctrl-C, the
/// terminal or IDE closing, a crash): `chy dev` keeps a pipe open on our
/// stdin, and the operating system closes it when `chy` exits.
fn exit_with_dev_parent() {
    if std::env::var_os("CHY_DEV_PARENT_PIPE").is_none() {
        return;
    }
    std::thread::spawn(|| {
        use std::io::Read;
        let mut buf = [0u8; 64];
        let mut stdin = std::io::stdin();
        // Returns 0 (end of input) or an error once `chy dev` is gone.
        while matches!(stdin.read(&mut buf), Ok(n) if n > 0) {}
        tracing::info!("chy dev stopped; shutting down");
        crate::logging::flush();
        std::process::exit(0);
    });
}

struct Inner {
    /// Set when there is no global middleware: dispatch without boxing.
    direct: Option<Arc<CompiledRouter>>,
    has_views: bool,
    health: crate::health::Health,
    endpoint: Endpoint,
    ctx: Arc<AppContext>,
    shutdown_timeout: Duration,
    header_read_timeout: Duration,
    body_read_timeout: Duration,
    write_timeout: Duration,
    max_connections: usize,
}

/// Default for [`App::max_connections`].
pub const DEFAULT_MAX_CONNECTIONS: usize = 10_000;

/// A compiled application that can handle requests in-process.
///
/// Used by the server, the testing helpers and static site generation.
#[derive(Clone)]
pub struct AppService {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for AppService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppService").finish_non_exhaustive()
    }
}

impl AppService {
    /// Handle one request.
    pub async fn call(&self, mut req: Request) -> Response {
        if req.uri().path() == crate::health::HEALTH_PATH && matches!(*req.method(), Method::GET | Method::HEAD) {
            return crate::extract::with_app_context(self.inner.ctx.clone(), self.inner.health.respond()).await;
        }
        // Only browser requests can get an HTML error page; remember what it needs.
        let html = req
            .headers()
            .get(http::header::ACCEPT)
            .map(|a| a.as_bytes().windows(9).any(|w| w == b"text/html"))
            .unwrap_or(false)
            .then(|| (req.method().clone(), req.uri().clone()));
        req.extensions_mut().insert(self.inner.ctx.clone());
        let asked = crate::optimize::Asked::of(req.method(), req.headers());
        // In development, requests collect their SQL (a test collects it itself).
        let log = (config::is_dev() && !crate::debug::is_recording())
            .then(|| (crate::debug::QueryLog::default(), req.method().clone(), req.uri().path().to_string()));
        let error_views = self.inner.has_views && html.is_some();
        let fut = async {
            let lang = &self.inner.ctx.lang;
            lang.refresh();
            let translated = lang.is_used();
            if translated {
                crate::lang::start_request(lang, req.headers());
            }
            crate::extract::state::share_query(req.uri());
            crate::static_files::remember_range(req.method(), req.headers());
            // Without APP_URL, development uses the address of the request.
            if self.inner.has_views || config::is_local() {
                crate::view::share_request(req.uri(), req.headers());
            }
            let res = match &self.inner.direct {
                Some(router) => router.dispatch(req).await,
                None => crate::handler::catch_panic((self.inner.endpoint)(req)).await,
            };
            let mut res = if error_views { self.with_error_view(res) } else { res };
            if translated {
                crate::lang::mark(lang, &mut res);
            }
            res
        };
        // The app's state is reachable from anywhere in this request
        // (`current_state`), e.g. for `Post::find(id)` without `&db`.
        let ctx = self.inner.ctx.clone();
        let res = match &log {
            Some((l, ..)) => crate::extract::with_app_context(ctx, crate::debug::collect_queries(l.clone(), fut)).await,
            None => crate::extract::with_app_context(ctx, fut).await,
        };
        if let Some((log, method, path)) = &log {
            crate::performance::report(method, path, log);
        }
        if let Some((method, uri)) = html {
            let path = uri.path();
            if let Some(report) = res.extensions().get::<ErrorReport>().cloned() {
                let (mut parts, _) = res.into_parts();
                let queries = log.map(|(l, ..)| l.queries().all).unwrap_or_default();
                let mut html = crate::dev_page::render_with_queries(&report, &method, path, config::is_dev(), &queries);
                html.push_str(&crate::navigation::live_reload());
                let new = Html(html).into_response();
                parts.headers.insert(
                    http::header::CONTENT_TYPE,
                    http::HeaderValue::from_static("text/html; charset=utf-8"),
                );
                parts.headers.remove(http::header::CONTENT_LENGTH);
                return Response::from_parts(parts, new.into_body());
            }
        }
        crate::optimize::finish(asked, self.inner.ctx.settings, res).await
    }

    /// Show a failed page with the app's own error view, if it has one. In
    /// development, server errors keep the page with the details.
    fn with_error_view(&self, res: Response) -> Response {
        let Some(report) = res.extensions().get::<ErrorReport>() else { return res };
        if report.status.is_server_error() && config::is_dev() {
            return res;
        }
        let Some(page) = self.inner.ctx.views.error_page(report) else { return res };
        let (mut parts, _) = res.into_parts();
        parts.extensions.remove::<ErrorReport>();
        parts.headers.remove(http::header::CONTENT_LENGTH);
        parts.headers.remove(http::header::CONTENT_ENCODING);
        parts.headers.insert(http::header::CONTENT_TYPE, http::HeaderValue::from_static("text/html; charset=utf-8"));
        Response::from_parts(parts, Html(page).into_response().into_body())
    }

    /// Run `fut` as a request of this app would, so that models and the cache
    /// find what the app registered.
    #[doc(hidden)]
    pub async fn scope<F: Future>(&self, fut: F) -> F::Output {
        crate::extract::with_app_context(self.inner.ctx.clone(), fut).await
    }

    /// Call a handler with a request made by the framework, such as a message
    /// from another service.
    #[doc(hidden)]
    pub async fn handle(&self, handler: &Endpoint, mut req: Request) -> Response {
        req.extensions_mut().insert(self.inner.ctx.clone());
        self.scope(async {
            let lang = &self.inner.ctx.lang;
            if lang.is_used() {
                crate::lang::start_request(lang, req.headers());
            }
            crate::handler::catch_panic(handler(req)).await
        })
        .await
    }

    /// Call a handler without a request. Its arguments come from the app.
    #[doc(hidden)]
    pub async fn run(&self, handler: &Endpoint) -> Result<()> {
        let mut req = Request::new(Body::default());
        req.extensions_mut().insert(self.inner.ctx.clone());
        let res = self.scope(handler(req)).await;
        if !res.status().is_client_error() && !res.status().is_server_error() {
            return Ok(());
        }
        let message = res
            .extensions()
            .get::<ErrorReport>()
            .map(|r| r.message.clone());
        Err(Error::new(
            res.status(),
            message.unwrap_or_else(|| format!("it answered {}", res.status())),
        ))
    }

    /// Generate a URL for a named route.
    pub fn url_for(&self, name: &str, params: &[(&str, &str)]) -> Result<String> {
        self.inner.ctx.names.url(name, params)
    }

    /// Get registered state.
    pub fn state<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.inner.ctx.state.get::<T>()
    }
}

/// Resolve when Ctrl-C or SIGTERM is received.
pub async fn shutdown_signal() {
    let ctrl_c = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = term => {},
    }
}

/// Serve an [`AppService`] on a listener until `signal` resolves, then
/// drain in-flight connections. Speaks HTTP/1.1 and HTTP/2 (h2c) and
/// supports protocol upgrades (WebSockets).
pub async fn serve(
    listener: TcpListener,
    service: AppService,
    signal: impl Future<Output = ()> + Send,
) -> Result<()> {
    let addr = listener.local_addr().ok();
    if let Some(a) = addr {
        // 0.0.0.0 / [::] mean "all interfaces" and cannot be opened in a browser.
        let url = if a.ip().is_unspecified() {
            format!("http://localhost:{} (all interfaces)", a.port())
        } else {
            format!("http://{a}")
        };
        tracing::info!("▐╳╳▌ Chyabrung listening on {url} ({})", config::environment());
    }
    // Dropped at the end, which writes what is left.
    let _logs = crate::logging::Background::start();
    let graceful = GracefulShutdown::new();
    let mut builder = auto::Builder::new(TokioExecutor::new());
    // Close connections that never finish sending their headers (slowloris)
    // and probe idle HTTP/2 connections so dead peers are dropped.
    builder
        .http1()
        .timer(TokioTimer::new())
        .header_read_timeout(service.inner.header_read_timeout);
    builder
        .http2()
        .timer(TokioTimer::new())
        .keep_alive_interval(Some(Duration::from_secs(60)))
        .keep_alive_timeout(Duration::from_secs(20));
    let mut signal = std::pin::pin!(signal);
    // One permit per open connection: at the limit, stop accepting until one closes.
    let permits = Arc::new(tokio::sync::Semaphore::new(service.inner.max_connections));
    loop {
        let next = async {
            let permit = permits.clone().acquire_owned().await;
            (permit, listener.accept().await)
        };
        tokio::select! {
            (permit, accepted) = next => {
                let Ok(permit) = permit else { break };
                let (stream, remote) = match accepted {
                    Ok(v) => v,
                    Err(e) => {
                        tracing::warn!("accept error: {e}");
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                };
                let _ = stream.set_nodelay(true);
                let stream = WriteTimeout::new(stream, service.inner.write_timeout);
                let svc = service.clone();
                let hyper_svc = hyper::service::service_fn(move |req: http::Request<hyper::body::Incoming>| {
                    let svc = svc.clone();
                    async move {
                        let mut req = req.map(|b| Body::with_idle_timeout(b, svc.inner.body_read_timeout));
                        req.extensions_mut().insert(ConnectInfo(remote));
                        Ok::<_, Infallible>(svc.call(req).await)
                    }
                });
                let conn = builder.serve_connection_with_upgrades(TokioIo::new(stream), hyper_svc);
                let conn = graceful.watch(conn.into_owned());
                crate::task::spawn(async move {
                    let _permit = permit;
                    if let Err(e) = conn.await {
                        tracing::debug!("connection error: {e}");
                    }
                });
            }
            _ = &mut signal => {
                tracing::info!("shutdown signal received, draining connections");
                break;
            }
        }
    }
    drop(listener);
    let timeout = service.inner.shutdown_timeout;
    tokio::select! {
        _ = graceful.shutdown() => tracing::info!("all connections closed, bye 👋"),
        _ = tokio::time::sleep(timeout) => tracing::warn!("timed out waiting for connections to close"),
    }
    Ok(())
}
