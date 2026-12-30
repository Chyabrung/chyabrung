//! Live pages: a page whose buttons and inputs call Rust functions on the
//! server, without JavaScript, an API or a page load.
//!
//! ```ignore
//! #[live]
//! pub struct Counter {
//!     count: i64,
//! }
//!
//! #[live]
//! impl Counter {
//!     async fn add(&mut self, n: i64) {
//!         self.count += n;
//!     }
//!
//!     async fn render(&self) -> View {
//!         view("counter", ())
//!     }
//! }
//!
//! route.live("/counter", Counter);
//! ```
//!
//! ```html
//! <button chy:click="add(1)">{{ count }}</button>
//! ```
//!
//! The fields are the state of the page. They travel with it, encrypted, so
//! the server keeps nothing between requests. The browser can only change
//! fields the view shows in a `chy:model`.

use crate::dev_page::escape;
use crate::error::{Error, Result};
use crate::extract::{read_body, FromRequestParts};
use crate::form::{FormState, SubmittedForm};
use crate::request::{Request, RequestExt};
use crate::response::{Html, IntoResponse, Redirect, Response};
use crate::validation::ValidationErrors;
use crate::view::View;
use futures_util::future::BoxFuture;
use http::request::Parts;
use http::StatusCode;
use regex::Regex;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::marker::PhantomData;
use std::sync::{Arc, OnceLock};

/// The directives a view can use.
const DIRECTIVES: &[&str] = &["click", "submit", "model", "loading", "poll", "confirm", "passkey", "key", "ignore"];

/// A page made with `#[live]`, for [`Route::live`](crate::Route::live).
pub struct LivePage<T>(PhantomData<fn() -> T>);

impl<T> LivePage<T> {
    #[doc(hidden)]
    pub const fn new() -> Self {
        Self(PhantomData)
    }
}

impl<T> std::fmt::Debug for LivePage<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(std::any::type_name::<T>())
    }
}

/// What `#[live]` on an `impl` block implements.
#[diagnostic::on_unimplemented(
    message = "`{Self}` has no live actions",
    note = "add `#[live] impl {Self} {{ async fn render(&self) -> View {{ ... }} }}`"
)]
pub trait Live: Default + Serialize + DeserializeOwned + Send + Sync + 'static {
    /// The functions the browser can call.
    #[doc(hidden)]
    const ACTIONS: &'static [&'static str];
    #[doc(hidden)]
    fn __mount<'a>(&'a mut self, parts: &'a mut Parts) -> BoxFuture<'a, Result<Outcome>>;
    #[doc(hidden)]
    fn __call<'a>(&'a mut self, args: Args, parts: &'a mut Parts) -> BoxFuture<'a, Result<Outcome>>;
    #[doc(hidden)]
    fn __render<'a>(&'a self, parts: &'a mut Parts) -> BoxFuture<'a, Result<View>>;
}

// ---- what actions take and return -------------------------------------------------

/// What happens after an action.
#[doc(hidden)]
#[derive(Debug)]
pub enum Outcome {
    /// Show the page again.
    Stay,
    /// Go to another page.
    Go(Redirect),
}

/// What an action can return: nothing, a [`Redirect`], or a `Result` of one.
#[diagnostic::on_unimplemented(
    message = "a live action cannot return `{Self}`",
    note = "return nothing, a `Redirect`, `Option<Redirect>`, or a `Result` of one"
)]
pub trait IntoOutcome {
    #[doc(hidden)]
    fn into_outcome(self) -> Result<Outcome>;
}

impl IntoOutcome for () {
    fn into_outcome(self) -> Result<Outcome> {
        Ok(Outcome::Stay)
    }
}

impl IntoOutcome for Redirect {
    fn into_outcome(self) -> Result<Outcome> {
        Ok(Outcome::Go(self))
    }
}

impl<T: IntoOutcome> IntoOutcome for Option<T> {
    fn into_outcome(self) -> Result<Outcome> {
        self.map_or(Ok(Outcome::Stay), T::into_outcome)
    }
}

impl<T: IntoOutcome, E: Into<Error>> IntoOutcome for std::result::Result<T, E> {
    fn into_outcome(self) -> Result<Outcome> {
        self.map_err(Into::into)?.into_outcome()
    }
}

/// What `render` can return: a [`View`] or a `Result` of one.
#[diagnostic::on_unimplemented(message = "`render` cannot return `{Self}`", note = "return a `View` or a `Result<View>`")]
pub trait IntoView {
    #[doc(hidden)]
    fn into_view(self) -> Result<View>;
}

impl IntoView for View {
    fn into_view(self) -> Result<View> {
        Ok(self)
    }
}

impl<E: Into<Error>> IntoView for std::result::Result<View, E> {
    fn into_view(self) -> Result<View> {
        self.map_err(Into::into)
    }
}

/// The action the browser asked for and the values in its brackets.
#[doc(hidden)]
#[derive(Debug, Default)]
pub struct Args {
    action: String,
    values: VecDeque<Value>,
    taken: usize,
}

impl Args {
    pub fn action(&self) -> &str {
        &self.action
    }

    fn next<T: DeserializeOwned>(&mut self) -> Result<T> {
        self.taken += 1;
        let Some(value) = self.values.pop_front() else {
            // One that is left out is `None`, if the argument can be that.
            return serde_json::from_value(Value::Null)
                .map_err(|_| Error::bad_request(format!("`{}` needs more values: number {} is missing", self.action, self.taken)));
        };
        lenient(&value).ok_or_else(|| Error::bad_request(format!("`{}` got a wrong value: number {} is `{value}`", self.action, self.taken)))
    }

    pub fn finish(&self) -> Result<()> {
        match self.values.len() {
            0 => Ok(()),
            n => Err(Error::bad_request(format!("`{}` got {n} value(s) too many", self.action))),
        }
    }

    pub fn unknown(&self) -> Error {
        Error::bad_request(format!("There is no action `{}`", self.action))
    }
}

/// Reads one argument of an action: from the request when its type is an
/// extractor (`Auth<User>`, `Session`), else from the values in the brackets.
#[doc(hidden)]
#[derive(Debug)]
pub struct Arg<T>(PhantomData<fn() -> T>);

impl<T> Arg<T> {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Self(PhantomData)
    }
}

#[doc(hidden)]
pub trait FromRequestArg<T> {
    fn take<'a>(&self, args: &'a mut Args, parts: &'a mut Parts) -> BoxFuture<'a, Result<T>>;
}

impl<T: FromRequestParts + 'static> FromRequestArg<T> for Arg<T> {
    fn take<'a>(&self, _: &'a mut Args, parts: &'a mut Parts) -> BoxFuture<'a, Result<T>> {
        Box::pin(T::from_request_parts(parts))
    }
}

// Found second, because it needs one more `&`.
#[doc(hidden)]
pub trait FromCallArg<T> {
    fn take<'a>(&self, args: &'a mut Args, parts: &'a mut Parts) -> BoxFuture<'a, Result<T>>;
}

impl<T: DeserializeOwned + Send + 'static> FromCallArg<T> for &Arg<T> {
    fn take<'a>(&self, args: &'a mut Args, _: &'a mut Parts) -> BoxFuture<'a, Result<T>> {
        let value = args.next();
        Box::pin(async move { value })
    }
}

/// The readings of a value from the page, whose inputs hold text: as it is,
/// as a number, and an empty one as `None`.
fn readings(value: &Value) -> Vec<Value> {
    let mut all = vec![value.clone()];
    if let Value::String(text) = value {
        let text = text.trim();
        if text.is_empty() {
            all.push(Value::Null);
        } else if let Ok(v @ (Value::Number(_) | Value::Bool(_))) = serde_json::from_str(text) {
            all.push(v);
        }
    }
    all
}

fn lenient<T: DeserializeOwned>(value: &Value) -> Option<T> {
    readings(value).into_iter().find_map(|v| serde_json::from_value(v).ok())
}

// ---- the state in the page ----------------------------------------------------------

type SealFn = dyn Fn(&str, &str) -> Result<String> + Send + Sync;
type OpenFn = dyn Fn(&str, &str) -> Option<String> + Send + Sync;

/// Encrypts the state of live pages. The session middleware puts it on requests.
#[doc(hidden)]
#[derive(Clone)]
pub struct Sealer {
    pub seal: Arc<SealFn>,
    pub open: Arc<OpenFn>,
}

impl std::fmt::Debug for Sealer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sealer")
    }
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    /// The fields of the page.
    state: Value,
    /// The fields the browser may change: those the view had in a `chy:model`.
    models: BTreeSet<String>,
    /// The messages shown on it, which stay when it only refreshes itself.
    #[serde(default)]
    errors: BTreeMap<String, Vec<String>>,
}

/// What `browser.js` sends.
#[derive(Deserialize)]
struct Update {
    state: String,
    #[serde(default)]
    set: Map<String, Value>,
    #[serde(default)]
    call: Option<(String, VecDeque<Value>)>,
}

/// `address.city` in the state.
fn field<'a>(state: &'a mut Value, path: &str) -> Option<&'a mut Value> {
    path.split('.').try_fold(state, |at, key| match at {
        Value::Object(map) => map.get_mut(key),
        Value::Array(list) => list.get_mut(key.parse::<usize>().ok()?),
        _ => None,
    })
}

/// Put what the user typed into the state. Values that do not fit a field
/// are left out and get a message.
fn apply<T: Live>(state: &mut Value, set: &Map<String, Value>) -> ValidationErrors {
    let mut errors = ValidationErrors::new();
    for (name, value) in set {
        let Some(old) = field(state, name).cloned() else {
            continue;
        };
        let fits = readings(value).into_iter().any(|v| {
            if let Some(slot) = field(state, name) {
                *slot = v;
            }
            T::deserialize(&*state).is_ok()
        });
        if !fits {
            if let Some(slot) = field(state, name) {
                *slot = old;
            }
            let label = name.rsplit('.').next().unwrap_or(name).replace('_', " ");
            errors.add(name.clone(), format!("The {label} field is not valid."));
        }
    }
    errors
}

/// `chy:click="add(1)"` → (`click`, `add(1)`). Text a user typed never
/// matches, because views escape its quotes.
fn directives(html: &str) -> impl Iterator<Item = (&str, &str)> {
    // Only in tags: a page can also show code with a `chy:click` in it.
    static TAG: OnceLock<Option<Regex>> = OnceLock::new();
    static ATTRIBUTE: OnceLock<Option<Regex>> = OnceLock::new();
    let tag = || {
        let skipped = r"<!--.*?-->|<script\b.*?</script>|<style\b.*?</style>";
        Regex::new(&format!(r#"(?is){skipped}|<[a-z][^\s>/"']*((?:[^"'>]|"[^"]*"|'[^']*')*)>"#)).ok()
    };
    let attribute = || Regex::new(r#"([^\s"'>/=]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|[^\s"'>]+))?"#).ok();
    let (tags, attributes) = (TAG.get_or_init(tag).as_ref(), ATTRIBUTE.get_or_init(attribute).as_ref());
    let inside = tags.into_iter().flat_map(move |re| re.captures_iter(html)).filter_map(|c| c.get(1)).map(|m| m.as_str());
    inside
        .filter(|tag| tag.contains("chy:"))
        .flat_map(move |tag| attributes.into_iter().flat_map(move |re| re.captures_iter(tag)))
        .filter_map(|c| {
            let name = c.get(1)?.as_str().strip_prefix("chy:")?;
            // Without a value there is nothing to check.
            let value = c.get(2).or_else(|| c.get(3))?.as_str();
            Some((name.split('.').next().unwrap_or(name), value.trim()))
        })
}

fn list(names: impl IntoIterator<Item = impl std::fmt::Display>) -> String {
    names.into_iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", ")
}

/// In development, say what is wrong with the directives of a page.
fn check<T: Live>(html: &str, state: &mut Value) -> Result<()> {
    let page = std::any::type_name::<T>().rsplit("::").next().unwrap_or_default();
    for (name, value) in directives(html) {
        let problem = match name {
            "click" | "submit" => {
                let action = value.split('(').next().unwrap_or_default().trim();
                (!T::ACTIONS.contains(&action)).then(|| {
                    let all = if T::ACTIONS.is_empty() { "none yet".to_string() } else { list(T::ACTIONS) };
                    format!("chy:{name}=\"{value}\" calls `{action}`, but {page} has no `async fn {action}`. Its actions: {all}")
                })
            }
            "model" => field(state, value).is_none().then(|| {
                let fields = state.as_object().map(|o| list(o.keys())).unwrap_or_default();
                format!("chy:model=\"{value}\" needs a field `{value}`, but {page} has none. Its fields: {fields}")
            }),
            "loading" => (!value.is_empty() && !T::ACTIONS.contains(&value) && field(state, value).is_none())
                .then(|| format!("chy:loading=\"{value}\" waits for `{value}`, but {page} has no such action or field")),
            _ => wrong_anywhere(name, value),
        };
        if let Some(problem) = problem {
            return Err(Error::internal(problem));
        }
    }
    Ok(())
}

/// `5s` or `1m`, at least a second.
fn is_interval(text: &str) -> bool {
    text.strip_suffix(['s', 'm']).and_then(|n| n.parse::<u32>().ok()).is_some_and(|n| n > 0)
}

/// What is wrong with a directive on any page.
fn wrong_anywhere(name: &str, value: &str) -> Option<String> {
    if name == "poll" {
        return (!is_interval(value)).then(|| format!("chy:poll=\"{value}\" needs a time in seconds or minutes, like `5s` or `1m`"));
    }
    unknown(name)
}

fn unknown(name: &str) -> Option<String> {
    (!DIRECTIVES.contains(&name)).then(|| format!("There is no `chy:{name}`. There are {}", list(DIRECTIVES.iter().map(|d| format!("chy:{d}")))))
}

/// In development, say when a normal page uses what only live pages can.
pub(crate) fn check_plain(html: &str) -> Result<()> {
    for (name, value) in directives(html) {
        if matches!(name, "click" | "submit" | "model" | "loading") {
            return Err(Error::internal(format!(
                "chy:{name}=\"{value}\" works in live pages only: make one with `chy make:live` and show it with `route.live(...)`"
            )));
        }
        if let Some(problem) = wrong_anywhere(name, value) {
            return Err(Error::internal(problem));
        }
    }
    Ok(())
}

// ---- requests -----------------------------------------------------------------------

/// State made for one page of one kind cannot be used on another.
fn context<T>(parts: &Parts) -> String {
    format!("{} {}", std::any::type_name::<T>(), parts.uri.path())
}

fn sealer(parts: &Parts) -> Result<Sealer> {
    parts.extensions.get::<Sealer>().cloned().ok_or_else(|| {
        Error::internal("Live pages keep their state encrypted with the key of your sessions: add `.middleware(sessions(key))` to your app")
    })
}

/// `browser.js` hides what has `chy:loading`; this does it until that runs.
fn hide_loading(mut html: String) -> String {
    if html.contains("chy:loading") {
        if let Some(head) = html.find("</head>") {
            html.insert_str(head, "<style>[chy\\:loading]:not([data-loading]){display:none!important}</style>");
        }
    }
    html
}

/// The HTML of the page with its state in it.
async fn show<T: Live>(page: &T, parts: &mut Parts, invalid: &ValidationErrors, errors: BTreeMap<String, Vec<String>>) -> Result<Response> {
    if !errors.is_empty() {
        crate::view::share_form(FormState { errors: errors.clone(), ..Default::default() });
    }
    let sealer = sealer(parts)?;
    let mut state = serde_json::to_value(page)?;
    let html = page.__render(parts).await?.render_live(&state)?;
    if cfg!(debug_assertions) {
        check::<T>(&html, &mut state)?;
    }
    let models: BTreeSet<String> = directives(&html)
        .filter(|(name, value)| *name == "model" && field(&mut state, value).is_some())
        .map(|(_, value)| value.to_string())
        .collect();
    // An input keeps what the user typed when it did not fit its field.
    let values: BTreeMap<&str, Value> =
        models.iter().filter(|m| invalid.get(m).is_none()).filter_map(|m| Some((m.as_str(), field(&mut state, m)?.clone()))).collect();
    let values = escape(&serde_json::to_string(&values)?);
    let failed = if errors.is_empty() { "" } else { " data-failed" };
    let sealed = (sealer.seal)(&serde_json::to_string(&Snapshot { state, models, errors })?, &context::<T>(parts))?;
    let end = html
        .to_ascii_lowercase()
        .rfind("</body")
        .ok_or_else(|| Error::internal("A live page needs a whole page: start its view with {% extends \"layouts.app\" %}"))?;
    let html =
        format!("{}<template id=\"chy-live\" data-state=\"{sealed}\" data-values=\"{values}\"{failed}></template>{}", &html[..end], &html[end..]);
    let mut res = Html(crate::navigation::enhance(hide_loading(html))).into_response();
    res.headers_mut().insert(http::header::CACHE_CONTROL, http::HeaderValue::from_static("no-store"));
    Ok(res)
}

pub(crate) async fn open<T: Live>(req: Request) -> Result<Response> {
    let (mut parts, _) = req.into_parts();
    let mut page = T::default();
    match page.__mount(&mut parts).await? {
        Outcome::Go(to) => Ok(to.into_response()),
        Outcome::Stay => show(&page, &mut parts, &ValidationErrors::new(), BTreeMap::new()).await,
    }
}

pub(crate) async fn update<T: Live>(req: Request) -> Result<Response> {
    // Other sites cannot send this header, with or without `csrf()`.
    if req.header("x-chy-live").is_none() {
        return Err(Error::bad_request("Only the page itself can call its actions"));
    }
    let (mut parts, body) = req.into_parts();
    let body = read_body(Request::from_parts(parts.clone(), body)).await?;
    let update: Update = serde_json::from_slice(&body).map_err(|_| Error::bad_request("This is not a call of a live page"))?;
    let expired = || Error::new(StatusCode::from_u16(419).unwrap_or(StatusCode::CONFLICT), "This page is out of date").with_code("page_expired");
    let opened = (sealer(&parts)?.open)(&update.state, &context::<T>(&parts)).ok_or_else(expired)?;
    let Snapshot { mut state, models, errors: shown } = serde_json::from_str(&opened).map_err(|_| expired())?;
    if let Some(name) = update.set.keys().find(|k| !models.contains(*k)) {
        return Err(Error::forbidden(format!("`{name}` cannot be changed from the page")));
    }
    let only_refreshes = update.call.is_none() && update.set.is_empty();
    let mut errors = apply::<T>(&mut state, &update.set);
    let mut page: T = serde_json::from_value(state).map_err(|_| expired())?;
    let invalid = errors.clone();
    if let (true, Some((action, values))) = (errors.is_empty(), update.call) {
        match page.__call(Args { action, values, taken: 0 }, &mut parts).await {
            Ok(Outcome::Stay) => {}
            // Always a GET: a repeated POST would call the action there.
            Ok(Outcome::Go(to)) => return Ok(Redirect::to(to.location()).into_response()),
            Err(e) => match FormState::from_failure(&e.report(), &SubmittedForm::default()) {
                Some(form) => errors.fields = form.errors,
                None => return Err(e),
            },
        }
    }
    let messages = if only_refreshes { shown } else { errors.fields };
    show(&page, &mut parts, &invalid, messages).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn finds_directives_but_not_in_typed_text() {
        let html = "<a chy:click=\"add(1)\" chy:model.live='q'\n chy:ignore> chy:click=&quot;x&quot;</a><p> chy:model </p>\
            <code> chy:click=\"no\"</code><i title=\" chy:poll='5'\"></i><!-- <a chy:poll=\"5\"> --><script>'<a chy:poll=\"5\">'</script>";
        let found: Vec<_> = directives(html).collect();
        assert_eq!(found, [("click", "add(1)"), ("model", "q")]);
        assert!(check_plain("<a chy:confirm=\"Sure?\">").is_ok());
        assert!(check_plain("<p chy:poll=\"5s\">").is_ok() && check_plain("<p chy:poll='1m'>").is_ok());
        for wrong in ["5", "0s", "s", "5h", ""] {
            assert!(check_plain(&format!("<p chy:poll=\"{wrong}\">")).is_err(), "{wrong}");
        }
        assert!(check_plain("<a chy:click=\"x\">").is_err() && check_plain("<a chy:clik=\"x\">").is_err());
    }

    #[test]
    fn typed_text_becomes_what_the_field_needs() {
        assert_eq!(lenient::<i64>(&json!(" 5 ")), Some(5));
        assert_eq!(lenient::<String>(&json!("5")), Some("5".into()));
        assert_eq!(lenient::<Option<i64>>(&json!("")), Some(None));
        assert_eq!(lenient::<i64>(&json!("five")), None);
        assert_eq!(field(&mut json!({ "a": [{ "b": 1 }] }), "a.0.b"), Some(&mut json!(1)));
    }
}
