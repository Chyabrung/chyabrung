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
//! | `{{ t("welcome", name=user.name) }}`, `locale` | a text in the visitor's language, and that language, see [`crate::lang`] |
//! | `theme` | `dark` or `light` when the visitor chose one, else empty |
//! | `{{ seo() }}`, `{{ seo_title("Home") }}` | tags for search engines and link previews, see [`crate::seo`] |
//! | `{{ react("Chart", sales=sales) }}` | a React component from `views/react/`, see [`crate::react`] |
//! | `{{ page_url(2) }}` | the current address with another `page` |
//! | `{{ post.created_at\|date("%d %b %Y") }}`, `{{ post.created_at\|for_humans }}` | dates |
//! | `{{ post.created_at\|bs_date("%-d %B %Y") }}`, `{{ invoice.due_on\|bs_format("%-d %B", nepali=true) }}` | dates in Bikram Sambat |
//! | `{{ order.total\|money("NPR") }}`, `{{ order.total\|in_words }}` | numbers and money |

use crate::number::{DecimalText, Num};
use crate::time::{BsDate, Date, ZonedDateTime};
use crate::error::{Error, ErrorReport, Result};
use crate::extract::{request_local, Cookies};
use crate::extract::state::current_app;
use crate::form::{CsrfToken, FormState};
use crate::response::{Html, IntoResponse, Response};
use minijinja::functions::Function;
use minijinja::value::{merge_maps, FunctionArgs, FunctionResult, Kwargs};
use minijinja::{AutoEscape, Environment, ErrorKind, UndefinedBehavior};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::future::Future;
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
    View { name: name.to_string(), data: Value::from_serialize(&data), extra: Data::default(), later: Vec::new() }
}

/// A view and its data, ready to be returned from a handler. Made by [`view`].
pub struct View {
    name: String,
    data: Value,
    extra: Data,
    later: Vec<crate::navigation::Later>,
}

impl std::fmt::Debug for View {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let later: Vec<_> = self.later.iter().map(|(name, _)| name).collect();
        f.debug_struct("View").field("name", &self.name).field("data", &self.data).field("extra", &self.extra).field("later", &later).finish()
    }
}

impl View {
    /// Add one more value.
    pub fn with(mut self, key: &str, value: impl Serialize) -> Self {
        self.extra.insert(key, &value);
        self
    }

    /// What search engines and link previews show for this page. The layout
    /// has `{{ seo() }}` in its `<head>`, which `chy add seo` puts there.
    /// `image` is an address like `/assets/shoes.jpg`, or `None`.
    ///
    /// ```
    /// # use chyabrung_core::prelude::*;
    /// async fn about() -> View {
    ///     view("about", ()).seo("About us", "Shoes made by hand since 1998", None)
    /// }
    /// ```
    ///
    /// Of a long description, only the first words are used.
    pub fn seo<'a>(self, title: impl AsRef<str>, description: impl AsRef<str>, image: impl Into<Option<&'a str>>) -> Self {
        self.with("_seo_title", title.as_ref()).with("_seo_description", description.as_ref()).with("_seo_image", image.into())
    }

    /// Ask search engines to leave this page out.
    pub fn noindex(self) -> Self {
        self.with("_seo_hidden", true)
    }

    /// Show the page at once, and this part of it when it is ready. The view
    /// has an element for it, with what to show until then:
    /// `<div data-later="stats">Loading…</div>`.
    ///
    /// ```
    /// # use chyabrung_core::prelude::*;
    /// # async fn slow_report() -> Result<u32> { Ok(1) }
    /// async fn dashboard() -> View {
    ///     view("dashboard", ()).later("stats", async {
    ///         let total = slow_report().await?;
    ///         Ok(view("dashboard.stats", data! { total }))
    ///     })
    /// }
    /// ```
    ///
    /// Several parts run at the same time, and each is shown when it is ready.
    pub fn later(mut self, name: &str, part: impl Future<Output = Result<View>> + Send + 'static) -> Self {
        self.later.push((name.to_string(), Box::pin(part)));
        self
    }

    /// The HTML, e.g. to store or send it elsewhere. Without the parts of [`later`](Self::later).
    pub fn render(&self) -> Result<String> {
        self.render_over(&Data::default())
    }

    /// The HTML of a live page, whose `fields` the view can use too.
    pub(crate) fn render_live(&self, fields: &impl Serialize) -> Result<String> {
        if let Some((name, _)) = self.later.first() {
            return Err(Error::internal(format!(
                "`.later(\"{name}\", ...)` does not work in a live page: use `data-load` in an element with `chy:ignore`"
            )));
        }
        self.render_over(fields)
    }

    /// The HTML, with `fields` for the values the view was not given.
    fn render_over(&self, fields: &impl Serialize) -> Result<String> {
        let mut sources = vec![Value::from_serialize(&self.extra)];
        if !self.data.is_none() {
            sources.push(self.data.clone());
        }
        sources.push(Value::from_serialize(fields));
        let data = merge_maps(sources);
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
        let page = self.render().and_then(|html| {
            if cfg!(debug_assertions) {
                crate::live::page::check_plain(&html)?;
            }
            Ok(html)
        });
        match page {
            Ok(html) if self.later.is_empty() => Html(crate::navigation::enhance(html)).into_response(),
            Ok(html) => crate::navigation::stream(html, self.later),
            Err(e) => e.into_response(),
        }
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
    query: String,
    origin: Option<String>,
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

/// What every view knows about the request.
pub(crate) fn share_request(uri: &http::Uri, headers: &http::HeaderMap) {
    let cookies = Cookies::from_headers(headers);
    let theme = cookies.get("chy_theme").filter(|t| matches!(*t, "dark" | "light")).unwrap_or_default();
    let locale = crate::lang::locale();
    with_request(|r| {
        // A link to `//example.com` leaves the site, and a visitor can be sent to such a path here.
        r.shared.insert("path", &format!("/{}", uri.path().trim_start_matches(['/', '\\'])));
        r.shared.insert("theme", theme);
        r.shared.insert("locale", &locale);
        r.query = uri.query().unwrap_or_default().to_string();
        let host = headers.get(http::header::HOST).and_then(|h| h.to_str().ok()).or_else(|| uri.authority().map(|a| a.as_str()));
        r.origin = host.map(|host| format!("http://{host}"));
    });
}

/// The start of the address in the browser, as it was sent.
pub(crate) fn request_origin() -> Option<String> {
    with_request(|r| r.origin.clone()).flatten()
}

/// The path, with `?page=` from the second page of a list on.
fn canonical_path() -> String {
    let (path, query) = with_request(|r| (r.shared.0.get("path").map(|p| p.to_string()).unwrap_or_default(), r.query.clone())).unwrap_or_default();
    let values: Vec<(String, String)> = serde_urlencoded::from_str(&query).unwrap_or_default();
    match values.iter().find(|(key, _)| key == "page").and_then(|(_, n)| n.parse::<u64>().ok()) {
        Some(n) if n > 1 => format!("{path}?page={n}"),
        _ => path,
    }
}

/// The day of a date, like `2024-05-01`.
pub(crate) fn day_of(value: &Value) -> Option<String> {
    read_date(value).ok().flatten()?;
    value.to_string().trim().get(..10).map(str::to_string)
}

/// The messages of `session.toast(...)`; `browser.js` shows them.
pub(crate) fn toasts() -> String {
    let read = with_request(|r| r.session.clone()).flatten();
    let Some(serde_json::Value::Array(toasts)) = read.and_then(|read| read("_toasts")) else { return String::new() };
    let text = |v: &serde_json::Value, key: &str| crate::dev_page::escape(v[key].as_str().unwrap_or_default());
    toasts.iter().map(|t| format!("<div data-toast=\"{}\" role=\"status\">{}</div>", text(t, "kind"), text(t, "message"))).collect()
}

/// The current address with `page` set to `number`.
fn page_url(number: u64) -> String {
    let (path, query) = with_request(|r| (r.shared.0.get("path").map(|p| p.to_string()).unwrap_or_default(), r.query.clone())).unwrap_or_default();
    let mut values: Vec<(String, String)> = serde_urlencoded::from_str(&query).unwrap_or_default();
    values.retain(|(key, _)| key != "page");
    values.push(("page".into(), number.to_string()));
    format!("{path}?{}", serde_urlencoded::to_string(values).unwrap_or_default())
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
    /// The views that plugins bring, such as `reports::index`.
    plugins: Arc<HashMap<String, &'static str>>,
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

/// `posts.index` → `posts/index.chy.rs`, and `reports::index`, a view of a
/// plugin, → `plugins/reports/index.chy.rs`; `None` for names that are not views.
fn file_of(name: &str) -> Option<String> {
    let valid = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-');
    let (folder, view) = match name.split_once("::") {
        Some((plugin, view)) if valid(plugin) => (format!("plugins/{plugin}/"), view),
        Some(_) => return None,
        None => (String::new(), name),
    };
    view.split('.').all(valid).then(|| format!("{folder}{}.chy.rs", view.replace('.', "/")))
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
        set_loader(&mut env, dir.clone(), Arc::default());
        add_helpers(&mut env);
        let folder = dir.clone();
        env.add_function("react", move |state: &minijinja::State, name: &str, given: Kwargs| {
            let mut props = serde_json::Map::new();
            let mut inside = String::new();
            for key in given.args() {
                let value: Value = given.get(key)?;
                if key == "caller" {
                    // `{% call react("Chart") %}Loading…{% endcall %}`
                    inside = value.call(state, &[])?.to_string();
                } else if value.is_undefined() {
                    return Err(failed(format!("`react(\"{name}\", {key}=...)`: the view has no such value")));
                } else {
                    let value = serde_json::to_value(&value).map_err(|e| failed(format!("`{key}` cannot be given to React: {e}")))?;
                    props.insert(key.to_string(), value);
                }
            }
            crate::react::tag(&folder, name, &props.into(), &inside).map(Value::from_safe_string).map_err(|e| failed(e.message()))
        });
        Self { dir, env, shared: Data::default(), plugins: Arc::default() }
    }

    /// Add the views of plugins. A file in `plugins/` of the folder goes first.
    pub(crate) fn with_plugins(mut self, views: HashMap<String, &'static str>) -> Self {
        self.plugins = Arc::new(views);
        set_loader(&mut self.env, self.dir.clone(), self.plugins.clone());
        self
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
        self.plugins.contains_key(name) || file_of(name).is_some_and(|f| self.dir.join(f).is_file())
    }

    /// The views of the plugins: their names and sources.
    pub(crate) fn plugins(&self) -> &HashMap<String, &'static str> {
        &self.plugins
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    pub(crate) fn env(&self) -> &Environment<'static> {
        &self.env
    }

    /// The HTML of the view `name`.
    pub fn render(&self, name: &str, data: impl Serialize) -> Result<String> {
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
        let template = env.get_template(name).map_err(|e| match e.kind() {
            ErrorKind::TemplateNotFound => self.missing(name),
            _ => self.explain(&e),
        })?;
        template.render(context).map_err(|e| self.explain(&e))
    }

    fn missing(&self, name: &str) -> Error {
        if let (Some((plugin, _)), Some(_)) = (name.split_once("::"), file_of(name)) {
            let start = format!("{plugin}::");
            let mut has: Vec<&str> = self.plugins.keys().filter(|v| v.starts_with(&start)).map(String::as_str).collect();
            has.sort_unstable();
            return Error::internal(if has.is_empty() {
                format!("There is no view `{name}`: no plugin `{plugin}` with views is added to the app with `.plugin(...)`")
            } else {
                format!("There is no view `{name}`: the plugin has {}", has.join(", "))
            });
        }
        Error::internal(match file_of(name) {
            Some(file) => format!("There is no view `{name}`: create {}/{file} (`chy make:view {name}` does it for you)", self.dir.display()),
            None => format!("`{name}` is not a view name: use letters, numbers, - and _, with dots for folders, e.g. `posts.index`"),
        })
    }

    /// The error page view for a failed request: `errors.404` for its status,
    /// else `errors.error`. Both get `status`, `message` and `details`.
    pub(crate) fn error_page(&self, report: &ErrorReport) -> Option<String> {
        let status = report.status;
        let own = format!("errors.{}", status.as_u16());
        let name = [own.as_str(), "errors.error"].into_iter().find(|n| self.exists(n))?;
        let (message, details) = if status.is_server_error() {
            (status.canonical_reason().unwrap_or("Something went wrong").to_string(), None)
        } else {
            (report.message.clone(), report.details.as_ref())
        };
        match self.render(
            name,
            crate::data! { status: status.as_u16(), message, details },
        ) {
            Ok(html) => Some(crate::navigation::enhance(html)),
            Err(e) => {
                tracing::error!("the error page failed: {}", e.message());
                None
            }
        }
    }

    /// The file and line where a view failed, and what is wrong there.
    pub(crate) fn locate(&self, error: &minijinja::Error) -> (Option<String>, Option<usize>, String) {
        let e = failing(error);
        let what = match e.kind() {
            ErrorKind::UndefinedError => {
                "a value used here was not given to the view: add it to `data! { ... }`, or write `{{ name|default(\"\") }}` if it can be missing".to_string()
            }
            _ => e.detail().map(str::to_owned).unwrap_or_else(|| e.kind().to_string()),
        };
        (e.name().and_then(file_of), e.line(), what)
    }

    /// Say where a view failed, with the line itself.
    fn explain(&self, error: &minijinja::Error) -> Error {
        let (file, line, what) = self.locate(error);
        // A view that only the plugin has is not a file of the app.
        let inner = failing(error).name().and_then(|name| Some((name, *self.plugins.get(name)?)));
        if let (Some((name, source)), Some(file)) = (inner, &file) {
            if !self.dir.join(file).is_file() {
                let code = line.and_then(|n| source.lines().nth(n - 1)).map(|l| format!("\n\n    {}", l.trim())).unwrap_or_default();
                let line = line.map(|n| format!(", line {n}")).unwrap_or_default();
                return Error::internal(format!("The view `{name}` of a plugin{line}: {what}{code}"));
            }
        }
        let place = match (&file, line) {
            (Some(file), Some(line)) => format!("{}/{file}:{line}", self.dir.display()),
            (Some(file), None) => format!("{}/{file}", self.dir.display()),
            _ => "The view".into(),
        };
        let source = file.and_then(|f| std::fs::read_to_string(self.dir.join(f)).ok());
        let line = source.as_deref().zip(line).and_then(|(s, n)| s.lines().nth(n - 1)).map(str::trim).unwrap_or_default();
        let code = if line.is_empty() { String::new() } else { format!("\n\n    {line}") };
        Error::internal(format!("{place}: {what}{code}"))
    }
}

/// The error of the view where it went wrong, not of the views that show it.
fn failing(error: &minijinja::Error) -> &minijinja::Error {
    let mut e = error;
    while let Some(inner) = std::error::Error::source(e).and_then(|s| s.downcast_ref::<minijinja::Error>()) {
        e = inner;
    }
    e
}

/// Find views in the folder `dir`, and then those of the plugins.
fn set_loader(env: &mut Environment<'static>, dir: PathBuf, plugins: Arc<HashMap<String, &'static str>>) {
    env.set_loader(move |name| {
        let Some(file) = file_of(name) else { return Ok(None) };
        let source = match std::fs::read_to_string(dir.join(file)) {
            Ok(source) => source,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => match plugins.get(name) {
                Some(source) => source.to_string(),
                None => return Ok(None),
            },
            Err(e) => return Err(minijinja::Error::new(ErrorKind::InvalidOperation, format!("cannot read view `{name}`")).with_source(e)),
        };
        Ok(Some(crate::rust_script::replace(crate::navigation::mark_content(source, name))))
    });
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

/// A date given to a view: a day, which is the same in every timezone, or a moment.
enum ViewDate {
    Day(Date),
    Moment(ZonedDateTime),
}

fn read_date(value: &Value) -> std::result::Result<Option<ViewDate>, minijinja::Error> {
    if value.is_none() || value.is_undefined() {
        return Ok(None);
    }
    let text = value.to_string();
    let day = text.parse().map(ViewDate::Day).ok().filter(|_| text.trim().len() == 10);
    day.or_else(|| text.parse().map(ViewDate::Moment).ok()).map(Some).ok_or_else(|| failed(format!("`{value}` is not a date")))
}

/// The options `nepali=true` and `words=true` of the date filters.
fn language(options: &Kwargs) -> std::result::Result<(bool, bool), minijinja::Error> {
    let on = |name| Ok::<_, minijinja::Error>(options.get::<Option<bool>>(name)?.unwrap_or(false));
    let read = (on("nepali")?, on("words")?);
    options.assert_all_used()?;
    Ok(read)
}

/// Write a day in Bikram Sambat, for `bs_date` and `bs_format`.
fn write_bs(day: BsDate, pattern: Option<&str>, options: &Kwargs) -> std::result::Result<String, minijinja::Error> {
    let pattern = pattern.unwrap_or("%d %B %Y");
    let text = match language(options)? {
        (true, true) => Ok(day.in_nepali_words()),
        (false, true) => Ok(day.in_words()),
        (true, false) => day.try_format_nepali(pattern),
        (false, false) => day.try_format(pattern),
    };
    text.map_err(|e| failed(e.to_string()))
}

/// Give a number, or a text holding one, to `write`. Nothing stays nothing.
fn write_number(value: &Value, write: impl Fn(&dyn Num) -> String) -> std::result::Result<String, minijinja::Error> {
    if value.is_none() || value.is_undefined() {
        return Ok(String::new());
    }
    let text = value.to_string();
    if let Ok(n) = text.trim().parse::<i128>() {
        return Ok(write(&n));
    }
    if let Some(n) = DecimalText::read(text.trim()) {
        return Ok(write(&n));
    }
    let n = text.trim().parse::<f64>().ok().filter(|n| n.is_finite());
    n.map(|n| write(&n)).ok_or_else(|| failed(format!("`{value}` is not a number")))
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
    env.add_function("page_url", page_url);
    env.add_function("t", |key: &str, given: Kwargs| {
        let mut values = Vec::new();
        for name in given.args() {
            values.push((name, given.get::<Value>(name)?.to_string()));
        }
        Ok::<_, minijinja::Error>(crate::lang::translate(key, &values))
    });
    env.add_function("seo_title", |state: &minijinja::State, default: &str| {
        state.lookup("_seo_title").and_then(|t| t.as_str().map(str::to_string)).unwrap_or_else(|| default.to_string())
    });
    env.add_function("seo", |state: &minijinja::State, given: Kwargs| {
        let value = |name: &str| -> std::result::Result<Option<String>, minijinja::Error> {
            Ok(given.get::<Option<String>>(name)?.or_else(|| state.lookup(&format!("_seo_{name}"))?.as_str().map(str::to_string)))
        };
        let page = crate::seo::Page {
            title: value("title")?,
            description: value("description")?,
            image: value("image")?,
            canonical: value("canonical")?,
            hidden: given.get::<Option<bool>>("noindex")?.unwrap_or(false) || state.lookup("_seo_hidden").is_some_and(|v| v.is_true()),
            address: canonical_path(),
        };
        given.assert_all_used()?;
        Ok::<_, minijinja::Error>(Value::from_safe_string(crate::seo::tags(&page)))
    });
    #[cfg(feature = "images")]
    env.add_function("image", |url: &str, given: Kwargs| {
        let options = crate::images::Options {
            alt: given.get::<Option<String>>("alt")?.ok_or_else(|| failed("`image()` needs a text for people who cannot see it: alt=\"A cat\", or alt=\"\" for decoration"))?,
            class: given.get("class")?,
            sizes: given.get("sizes")?,
            width: given.get("width")?,
            eager: given.get::<Option<bool>>("eager")?.unwrap_or(false),
        };
        given.assert_all_used()?;
        crate::images::tag(url, &options).map(Value::from_safe_string).map_err(|e| failed(e.message()))
    });
    #[cfg(not(feature = "images"))]
    env.add_function("image", |_: &str, _: Kwargs| Err::<Value, _>(failed("`image()` needs the images feature: run `chy add images`")));
    env.add_filter("date", |value: Value, pattern: Option<&str>, options: Kwargs| {
        let tz: Option<&str> = options.get("tz")?;
        let language = language(&options)?;
        let pattern = pattern.unwrap_or("%d %b %Y");
        macro_rules! write {
            ($d:expr) => {
                match language {
                    (true, true) => Ok($d.in_nepali_words()),
                    (false, true) => Ok($d.in_words()),
                    (true, false) => $d.try_format_nepali(pattern),
                    (false, false) => $d.try_format(pattern),
                }
            };
        }
        let text = match (read_date(&value)?, tz) {
            (None, _) => Ok(String::new()),
            (Some(ViewDate::Day(d)), _) => write!(d),
            (Some(ViewDate::Moment(t)), None) => write!(t),
            (Some(ViewDate::Moment(t)), Some(tz)) => t.in_tz(tz).and_then(|t| write!(t)),
        };
        text.map_err(|e| failed(e.to_string()))
    });
    env.add_filter("comma", |value: Value| write_number(&value, |n| n.comma()));
    env.add_filter("lakh_comma", |value: Value| write_number(&value, |n| n.lakh_comma()));
    env.add_filter("in_words", |value: Value| write_number(&value, |n| n.in_words()));
    env.add_filter("in_lakh_words", |value: Value| write_number(&value, |n| n.in_lakh_words()));
    env.add_filter("in_nepali_words", |value: Value| write_number(&value, |n| n.in_nepali_words()));
    env.add_filter("money", |value: Value, code: &str| write_number(&value, |n| n.money(code)));
    env.add_filter("nepali_money", |value: Value| write_number(&value, |n| n.nepali_money()));
    env.add_filter("rupees_in_words", |value: Value| write_number(&value, |n| n.rupees_in_words()));
    env.add_filter("rupees_in_nepali_words", |value: Value| write_number(&value, |n| n.rupees_in_nepali_words()));
    env.add_filter("nepali_digits", |value: Value| {
        if value.is_none() || value.is_undefined() { String::new() } else { crate::number::nepali_digits(&value.to_string()) }
    });
    env.add_filter("bs_date", |value: Value, pattern: Option<&str>, options: Kwargs| {
        let day = match read_date(&value)? {
            None => return Ok(String::new()),
            Some(ViewDate::Day(d)) => d.to_bs(),
            Some(ViewDate::Moment(t)) => t.to_bs(),
        };
        write_bs(day.map_err(|e| failed(e.to_string()))?, pattern, &options)
    });
    env.add_filter("bs_format", |value: Value, pattern: Option<&str>, options: Kwargs| {
        if value.is_none() || value.is_undefined() {
            return Ok(String::new());
        }
        let day = value.to_string().parse::<BsDate>().map_err(|e| failed(e.to_string()))?;
        write_bs(day, pattern, &options)
    });
    env.add_filter("for_humans", |value: Value| {
        Ok::<_, minijinja::Error>(match read_date(&value)? {
            None => String::new(),
            Some(ViewDate::Day(d)) => d.for_humans(),
            Some(ViewDate::Moment(t)) => t.for_humans(),
        })
    });
    env.add_filter("compact_for_humans", |value: Value| {
        Ok::<_, minijinja::Error>(match read_date(&value)? {
            None => String::new(),
            Some(ViewDate::Day(d)) => d.compact_for_humans(),
            Some(ViewDate::Moment(t)) => t.compact_for_humans(),
        })
    });
}
