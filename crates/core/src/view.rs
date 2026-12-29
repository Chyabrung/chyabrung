//! Views: HTML in `views/*.chy.rs` files, shown with `view("name", data)`.
//!
//! ```html
//! <!-- views/posts/index.chy.rs -->
//! {% extends "layouts.app" %}
//!
//! {% block content %}
//!   <h1>{{ title }}</h1>
//!   {% for post in posts %}
//!     <a href="/posts/{{ post.id }}">{{ post.title }}</a>
//!   {% else %}
//!     <p>No posts yet.</p>
//!   {% endfor %}
//! {% endblock %}
//! ```
//!
//! ```
//! # use chyabrung_core::prelude::*;
//! async fn index() -> View {
//!     let posts = vec!["First", "Second"];
//!     view("posts.index", data! { posts, title: "Latest posts" })
//! }
//! ```
//!
//! A dot in a name is a folder: `posts.index` is `views/posts/index.chy.rs`.
//! Values are HTML-escaped. In debug builds files are read again for every
//! page, so a change shows without a rebuild; release builds read each once.
//!
//! Every view can use:
//!
//! | In a view | Gives |
//! |---|---|
//! | `{{ csrf_field() }}` / `{{ csrf_token() }}` | the hidden form input / the token |
//! | `{{ old("title") }}` / `{{ old("title", post.title) }}` | what was typed before validation failed |
//! | `{{ error("title") }}`, `{% if has_errors() %}` | the first message for a field, whether there are any |
//! | `{{ session("status") }}` | a flashed or stored session value |
//! | `{{ route("posts.show", id=post.id) }}` | the URL of a named route |
//! | `path`, `auth` | the current path, who is logged in |
//! | `{{ post.created_at\|date("%d %b %Y") }}`, `{{ post.created_at\|ago }}` | dates |

use crate::date;
use crate::error::{Error, ErrorReport, Result};
use crate::extract::request_local;
use crate::extract::state::current_app;
use crate::form::{CsrfToken, FormState};
use crate::response::{Html, IntoResponse, Response};
use minijinja::functions::Function;
use minijinja::value::{merge_maps, FunctionArgs, FunctionResult, Kwargs};
use minijinja::{AutoEscape, Environment, ErrorKind, UndefinedBehavior};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub use minijinja;
pub use minijinja::Value;

// ---- the handler side ---------------------------------------------------------

/// Show the view `name` with `data`: [`data!`](crate::data), any
/// `Serialize` struct, or `()` for none.
///
/// ```
/// # use chyabrung_core::prelude::*;
/// async fn about() -> View {
///     view("about", ())
/// }
/// ```
pub fn view(name: &str, data: impl Serialize) -> View {
    View { name: name.to_string(), data: Value::from_serialize(&data), extra: Data::default() }
}

/// A view and its data, ready to be returned from a handler. Made by [`view`].
#[derive(Debug, Clone)]
pub struct View {
    name: String,
    data: Value,
    extra: Data,
}

impl View {
    /// Add one more value.
    pub fn with(mut self, key: &str, value: impl Serialize) -> Self {
        self.extra.insert(key, &value);
        self
    }

    /// The HTML, e.g. to store or send it elsewhere.
    pub fn render(&self) -> Result<String> {
        let data = merge_maps([Value::from_serialize(&self.extra), self.data.clone()]);
        match current_app() {
            Some(app) => app.views.render(&self.name, data),
            None => {
                static DEFAULT: OnceLock<Views> = OnceLock::new();
                DEFAULT.get_or_init(Views::default).render(&self.name, data)
            }
        }
    }
}

impl IntoResponse for View {
    fn into_response(self) -> Response {
        self.render().map(|html| Html(crate::navigation::enhance(html))).into_response()
    }
}

/// The values passed to a view, made by [`data!`](crate::data).
#[derive(Debug, Clone, Default, Serialize)]
pub struct Data(BTreeMap<String, Value>);

impl Data {
    /// Add a value.
    pub fn insert(&mut self, key: &str, value: &(impl Serialize + ?Sized)) {
        self.0.insert(key.to_string(), Value::from_serialize(value));
    }
}

/// Values for a view: `data! { posts, title: "Latest posts" }`. A name on
/// its own passes the variable of that name.
#[macro_export]
macro_rules! data {
    (@add $map:ident;) => {};
    (@add $map:ident; $key:ident : $value:expr $(, $($rest:tt)*)?) => {
        $map.insert(stringify!($key), &$value);
        $crate::data!(@add $map; $($($rest)*)?);
    };
    (@add $map:ident; $key:ident $(, $($rest:tt)*)?) => {
        $map.insert(stringify!($key), &$key);
        $crate::data!(@add $map; $($($rest)*)?);
    };
    ($($body:tt)*) => {{
        #[allow(unused_mut)]
        let mut map = $crate::view::Data::default();
        $crate::data!(@add map; $($body)*);
        map
    }};
}

// ---- values of the current request ----------------------------------------------

type SessionReader = Arc<dyn Fn(&str) -> Option<serde_json::Value> + Send + Sync>;

#[derive(Default)]
struct RequestValues {
    csrf: Option<CsrfToken>,
    form: Option<FormState>,
    session: Option<SessionReader>,
    shared: Data,
}

/// What middleware makes available to the views of the current request.
fn with_request<T>(f: impl FnOnce(&mut RequestValues) -> T) -> Option<T> {
    let values = request_local("chy:view", || Arc::new(Mutex::new(RequestValues::default())))?;
    let mut values = values.lock().unwrap_or_else(|e| e.into_inner());
    Some(f(&mut values))
}

/// Give every view of the current request a value, e.g. from middleware:
/// `view::share("cart_count", 3)`. For the whole app use [`Views::share`].
pub fn share(key: &str, value: impl Serialize) {
    with_request(|r| r.shared.insert(key, &value));
}

#[doc(hidden)]
pub fn share_csrf(token: CsrfToken) {
    with_request(|r| r.csrf = Some(token));
}

#[doc(hidden)]
pub fn share_form(form: FormState) {
    with_request(|r| r.form = Some(form));
}

#[doc(hidden)]
pub fn share_session(read: impl Fn(&str) -> Option<serde_json::Value> + Send + Sync + 'static) {
    with_request(|r| r.session = Some(Arc::new(read)));
}

// ---- the views folder -------------------------------------------------------------

/// The views folder and what its views can use. An app with a `views/`
/// folder needs no setup; use this to add filters, functions and values:
///
/// ```no_run
/// # use chyabrung_core::prelude::*;
/// App::new().views(
///     Views::new("views")
///         .share("site_name", "My blog")
///         .filter("money", |cents: i64| format!("${}.{:02}", cents / 100, cents % 100)),
/// );
/// ```
#[derive(Clone)]
pub struct Views {
    dir: PathBuf,
    env: Environment<'static>,
    shared: Data,
}

impl std::fmt::Debug for Views {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Views").field("dir", &self.dir).finish_non_exhaustive()
    }
}

impl Default for Views {
    fn default() -> Self {
        Self::new("views")
    }
}

/// `posts.index` → `posts/index.chy.rs`; `None` for names that are not views.
fn file_of(name: &str) -> Option<String> {
    let valid = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-');
    name.split('.').all(valid).then(|| format!("{}.chy.rs", name.replace('.', "/")))
}

impl Views {
    /// Views in the folder `dir`.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        let mut env = Environment::new();
        env.set_auto_escape_callback(|_| AutoEscape::Html);
        env.set_undefined_behavior(UndefinedBehavior::SemiStrict);
        // An empty Option shows nothing instead of the word "none".
        env.set_formatter(|out, state, value| {
            if value.is_none() {
                return Ok(());
            }
            if value.is_safe() || state.auto_escape() != AutoEscape::Html {
                return minijinja::escape_formatter(out, state, value);
            }
            out.write_str(&crate::dev_page::escape(&value.to_string())).map_err(minijinja::Error::from)
        });
        let root = dir.clone();
        env.set_loader(move |name| {
            let Some(file) = file_of(name) else { return Ok(None) };
            match std::fs::read_to_string(root.join(file)) {
                Ok(source) => Ok(Some(crate::rust_script::replace(source))),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(minijinja::Error::new(ErrorKind::InvalidOperation, format!("cannot read view `{name}`")).with_source(e)),
            }
        });
        add_helpers(&mut env);
        Self { dir, env, shared: Data::default() }
    }

    /// Give every view a value.
    pub fn share(mut self, key: &str, value: impl Serialize) -> Self {
        self.shared.insert(key, &value);
        self
    }

    /// Add a filter: `{{ price|money }}`.
    pub fn filter<F, Rv, Args>(mut self, name: &'static str, f: F) -> Self
    where
        F: Function<Rv, Args>,
        Rv: FunctionResult,
        Args: for<'a> FunctionArgs<'a>,
    {
        self.env.add_filter(name, f);
        self
    }

    /// Add a function: `{{ icon("star") }}`.
    pub fn function<F, Rv, Args>(mut self, name: &'static str, f: F) -> Self
    where
        F: Function<Rv, Args>,
        Rv: FunctionResult,
        Args: for<'a> FunctionArgs<'a>,
    {
        self.env.add_function(name, f);
        self
    }

    /// Whether the view `name` exists.
    pub fn exists(&self, name: &str) -> bool {
        file_of(name).is_some_and(|f| self.dir.join(f).is_file())
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// The HTML of the view `name`.
    pub fn render(&self, name: &str, data: impl Serialize) -> Result<String> {
        if !self.exists(name) {
            let file = file_of(name).ok_or_else(|| {
                Error::internal(format!("`{name}` is not a view name: use letters, numbers, - and _, with dots for folders, e.g. `posts.index`"))
            })?;
            return Err(Error::internal(format!(
                "There is no view `{name}`: create {}/{file} (`chy make:view {name}` does it for you)",
                self.dir.display()
            )));
        }
        let shared = with_request(|r| Value::from_serialize(&r.shared)).unwrap_or_else(|| Value::from_serialize(Data::default()));
        let mut sources = vec![shared, Value::from_serialize(&self.shared)];
        let data = Value::from_serialize(&data);
        if !data.is_none() {
            sources.insert(0, data);
        }
        let context = merge_maps(sources);
        // A copy starts with no compiled views, so files are read again.
        let fresh;
        let env = if cfg!(debug_assertions) {
            fresh = self.env.clone();
            &fresh
        } else {
            &self.env
        };
        env.get_template(name).and_then(|t| t.render(context)).map_err(|e| self.explain(&e))
    }

    /// The error page view for a failed request: `errors.404` for its status,
    /// else `errors.error`. Both get `status` and `message`.
    pub(crate) fn error_page(&self, report: &ErrorReport) -> Option<String> {
        let status = report.status;
        let own = format!("errors.{}", status.as_u16());
        let name = [own.as_str(), "errors.error"].into_iter().find(|n| self.exists(n))?;
        let message = if status.is_server_error() {
            status.canonical_reason().unwrap_or("Something went wrong").to_string()
        } else {
            report.message.clone()
        };
        match self.render(name, crate::data! { status: status.as_u16(), message }) {
            Ok(html) => Some(crate::navigation::enhance(html)),
            Err(e) => {
                tracing::error!("the error page failed: {}", e.message());
                None
            }
        }
    }

    /// Say where a view failed, with the line itself.
    fn explain(&self, error: &minijinja::Error) -> Error {
        let mut e = error;
        while let Some(inner) = std::error::Error::source(e).and_then(|s| s.downcast_ref::<minijinja::Error>()) {
            e = inner;
        }
        let place = match (e.name().and_then(file_of), e.line()) {
            (Some(file), Some(line)) => format!("{}/{file}:{line}", self.dir.display()),
            (Some(file), None) => format!("{}/{file}", self.dir.display()),
            _ => "The view".into(),
        };
        let source = e.name().and_then(file_of).and_then(|f| std::fs::read_to_string(self.dir.join(f)).ok());
        let line = source.as_deref().zip(e.line()).and_then(|(s, n)| s.lines().nth(n - 1)).map(str::trim).unwrap_or_default();
        let what = match e.kind() {
            ErrorKind::UndefinedError => {
                "a value used here was not given to the view: add it to `data! { ... }`, or write `{{ name|default(\"\") }}` if it can be missing".to_string()
            }
            _ => e.detail().map(str::to_owned).unwrap_or_else(|| e.kind().to_string()),
        };
        let code = if line.is_empty() { String::new() } else { format!("\n\n    {line}") };
        Error::internal(format!("{place}: {what}{code}"))
    }
}

// ---- helpers ------------------------------------------------------------------------

fn failed(message: impl Into<String>) -> minijinja::Error {
    minijinja::Error::new(ErrorKind::InvalidOperation, message.into())
}

fn csrf() -> std::result::Result<CsrfToken, minijinja::Error> {
    with_request(|r| r.csrf.clone()).flatten().ok_or_else(|| failed("there is no CSRF token: add `.middleware(csrf())` to your app"))
}

fn has_errors() -> bool {
    with_request(|r| r.form.is_some()).unwrap_or(false)
}

fn read_date(value: &Value) -> std::result::Result<Option<chrono::DateTime<chrono::Utc>>, minijinja::Error> {
    if value.is_none() || value.is_undefined() {
        return Ok(None);
    }
    date::parse(&value.to_string()).map(Some).ok_or_else(|| failed(format!("`{value}` is not a date")))
}

fn add_helpers(env: &mut Environment<'static>) {
    env.add_function("csrf_token", || csrf().map(|t| t.0));
    env.add_function("csrf_field", || {
        let failed = if has_errors() { " data-failed" } else { "" };
        csrf().map(|t| Value::from_safe_string(t.field().replacen('>', &format!("{failed}>"), 1)))
    });
    env.add_function("old", |field: &str, default: Option<Value>| {
        let typed = with_request(|r| r.form.as_ref().and_then(|f| f.old.get(field).cloned())).flatten();
        typed.map(Value::from).or(default).unwrap_or_else(|| Value::from(""))
    });
    env.add_function("error", |field: &str| {
        with_request(|r| r.form.as_ref().and_then(|f| f.errors.get(field)?.first().cloned())).flatten().map(Value::from).unwrap_or(Value::from(()))
    });
    env.add_function("has_errors", has_errors);
    env.add_function("session", |key: &str| {
        let read = with_request(|r| r.session.clone()).flatten();
        read.and_then(|read| read(key)).map(|v| Value::from_serialize(&v)).unwrap_or(Value::from(()))
    });
    env.add_function("route", |name: &str, params: Kwargs| {
        let app = current_app().ok_or_else(|| failed("`route()` works in views shown by a request"))?;
        let mut values = Vec::new();
        for key in params.args() {
            values.push((key, params.get::<Value>(key)?.to_string()));
        }
        let values: Vec<(&str, &str)> = values.iter().map(|(k, v)| (*k, v.as_str())).collect();
        app.urls().url(name, &values).map_err(|e| failed(e.message()))
    });
    env.add_filter("date", |value: Value, pattern: Option<&str>| {
        use std::fmt::Write;
        let mut out = String::new();
        if let Some(d) = read_date(&value)? {
            let pattern = pattern.unwrap_or("%d %b %Y");
            write!(out, "{}", d.format(pattern)).map_err(|_| failed(format!("`{pattern}` is not a date format, e.g. `%d %b %Y`")))?;
        }
        Ok::<_, minijinja::Error>(out)
    });
    env.add_filter("ago", |value: Value| Ok::<_, minijinja::Error>(read_date(&value)?.map(date::ago).unwrap_or_default()));
}
