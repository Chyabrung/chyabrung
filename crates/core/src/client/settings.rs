use crate::client::{Error, PendingRequest, Response};
use crate::extract::current_state;
use std::fmt;
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

pub(crate) type BeforeSending = Arc<dyn Fn(PendingRequest) -> PendingRequest + Send + Sync>;
pub(crate) type AfterResponse = Arc<dyn Fn(&Response) + Send + Sync>;
pub(crate) type Transport = Arc<dyn Fn(reqwest::ClientBuilder) -> reqwest::ClientBuilder + Send + Sync>;

static GLOBAL: RwLock<Option<Client>> = RwLock::new(None);
static DEFAULT: OnceLock<Client> = OnceLock::new();

/// The settings and open connections that requests share.
///
/// `client::get` and friends use the app's client. Register your own to
/// change its settings:
///
/// ```
/// # use chyabrung_core::prelude::*;
/// use chyabrung_core::client::Client;
///
/// let app = App::bare().state(
///     Client::new()
///         .timeout(10.seconds())
///         .user_agent("shop/1.0")
///         .after_response(|response| tracing::info!("{}", response.status())),
/// );
/// # use chyabrung_core::reexports::tracing;
/// ```
///
/// A service with its own settings can have its own `Client`, with the same
/// `get`, `post` and `base_url`. Make it once and keep it: each new client
/// starts without open connections.
#[derive(Clone)]
pub struct Client {
    pub(crate) timeout: Duration,
    connect_timeout: Duration,
    pub(crate) user_agent: String,
    pub(crate) before_sending: Vec<BeforeSending>,
    pub(crate) after_response: Vec<AfterResponse>,
    transport: Vec<Transport>,
    connections: Arc<OnceLock<reqwest::Client>>,
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("Client");
        d.field("timeout", &self.timeout).field("connect_timeout", &self.connect_timeout).field("user_agent", &self.user_agent);
        d.finish_non_exhaustive()
    }
}

macro_rules! verbs {
    ($($name:ident $method:literal),*) => {$(
        #[doc = concat!("A `", $method, "` request with this client.")]
        pub fn $name(&self, url: impl Into<String>) -> PendingRequest {
            PendingRequest::new(Some(self.clone())).$name(url)
        }
    )*};
}

impl Client {
    /// A client with a 30 second timeout, 10 seconds of which at most for
    /// connecting.
    pub fn new() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(10),
            user_agent: concat!("Chyabrung/", env!("CARGO_PKG_VERSION")).into(),
            before_sending: Vec::new(),
            after_response: Vec::new(),
            transport: Vec::new(),
            connections: Arc::default(),
        }
    }

    /// How long a request may take, unless it sets its own `timeout`.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// How long connecting may take.
    pub fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self.connections = Arc::default();
        self
    }

    /// The `User-Agent` header.
    pub fn user_agent(mut self, name: impl Into<String>) -> Self {
        self.user_agent = name.into();
        self
    }

    /// Change every request just before it is sent, retries included:
    /// `.before_sending(|request| request.header("x-app", "shop"))`.
    pub fn before_sending(mut self, hook: impl Fn(PendingRequest) -> PendingRequest + Send + Sync + 'static) -> Self {
        self.before_sending.push(Arc::new(hook));
        self
    }

    /// See every answer, those of retries included. A streamed answer is
    /// seen when its headers arrive, with an empty body.
    pub fn after_response(mut self, hook: impl Fn(&Response) + Send + Sync + 'static) -> Self {
        self.after_response.push(Arc::new(hook));
        self
    }

    /// Set what [`reqwest`] offers beyond this: proxies, certificates,
    /// redirects.
    ///
    /// ```
    /// use chyabrung_core::client::{reqwest, Client};
    /// let client = Client::new().configure_transport(|t| t.redirect(reqwest::redirect::Policy::none()));
    /// ```
    pub fn configure_transport(
        mut self,
        configure: impl Fn(reqwest::ClientBuilder) -> reqwest::ClientBuilder + Send + Sync + 'static,
    ) -> Self {
        self.transport.push(Arc::new(configure));
        self.connections = Arc::default();
        self
    }

    /// The client `client::get` and friends use:
    ///
    /// 1. in a request, the `Client` registered with `App::state(client)`;
    /// 2. otherwise the one set with [`Client::set_global`];
    /// 3. otherwise one with the default settings.
    pub fn current() -> Client {
        current_state::<Client>()
            .or_else(|| GLOBAL.read().unwrap_or_else(|e| e.into_inner()).clone())
            .unwrap_or_else(|| DEFAULT.get_or_init(Client::new).clone())
    }

    /// Make this the client used outside requests (jobs, commands, startup).
    pub fn set_global(client: Client) {
        *GLOBAL.write().unwrap_or_else(|e| e.into_inner()) = Some(client);
    }

    verbs! { get "GET", post "POST", put "PUT", patch "PATCH", delete "DELETE", head "HEAD" }

    /// A reusable starting point for requests to one service.
    pub fn base_url(&self, url: impl Into<String>) -> PendingRequest {
        PendingRequest::new(Some(self.clone())).base_url(url)
    }

    /// The transport, with `extra` settings if a request has its own.
    pub(crate) fn connections(&self, extra: &[Transport]) -> Result<reqwest::Client, Error> {
        if extra.is_empty() {
            if let Some(c) = self.connections.get() {
                return Ok(c.clone());
            }
        }
        let mut builder = reqwest::Client::builder().connect_timeout(self.connect_timeout);
        for configure in self.transport.iter().chain(extra) {
            builder = configure(builder);
        }
        let built = builder.build().map_err(|e| Error::transport(e, "any server"))?;
        if extra.is_empty() {
            return Ok(self.connections.get_or_init(|| built).clone());
        }
        Ok(built)
    }
}
