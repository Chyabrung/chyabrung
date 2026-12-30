//! Localization: an app that speaks several languages.
//!
//! Each language is a file in `lang/`, named by its code:
//!
//! ```toml
//! # lang/en.toml
//! welcome = "Welcome, {name}!"
//!
//! [cart]
//! items = { zero = "Your cart is empty", one = "One item", other = "{count} items" }
//! ```
//!
//! ```
//! # use chyabrung_core::prelude::*;
//! # let user = "Ann";
//! let text = t!("welcome", name = user);
//! let text = t!("cart.items", count = 3);
//! ```
//!
//! In a view: `{{ t("welcome", name=user.name) }}`.
//!
//! A request uses the language the visitor chose with [`remember`], else the
//! best match for their browser, else `APP_LOCALE` (default `en`). A text a
//! language does not have is shown in `APP_FALLBACK_LOCALE` (default `en`).
//!
//! The messages of failed validation come from the `[validation]` table, which
//! `chy make:lang` puts into new files.

use crate::config::env_value;
use crate::error::{Error, Result};
use crate::extract::state::current_app;
use crate::extract::{request_local, Cookie, Cookies};
use crate::response::Response;
use http::{header, HeaderMap, HeaderValue};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, SystemTime};

/// The texts the framework shows itself, in English.
#[doc(hidden)]
pub const ENGLISH: &str = include_str!("lang/en.toml");

/// The cookie that keeps the language a visitor chose.
const COOKIE: &str = "chy_locale";

type Texts = HashMap<String, String>;

tokio::task_local! {
    static SCOPED: Arc<Mutex<String>>;
}

fn built_in() -> &'static Texts {
    static TEXTS: OnceLock<Texts> = OnceLock::new();
    TEXTS.get_or_init(|| read(ENGLISH).unwrap_or_default())
}

/// Read a language file: `[cart] items = "x"` becomes `cart.items`.
fn read(source: &str) -> std::result::Result<Texts, String> {
    fn add(prefix: &str, table: toml::Table, out: &mut Texts) -> std::result::Result<(), String> {
        for (name, value) in table {
            let key = if prefix.is_empty() { name } else { format!("{prefix}.{name}") };
            match value {
                toml::Value::String(text) => {
                    out.insert(key, text);
                }
                toml::Value::Table(inner) => add(&key, inner, out)?,
                _ => return Err(format!("`{key}` must be a text in quotes")),
            }
        }
        Ok(())
    }
    let table: toml::Table = source.parse().map_err(|e: toml::de::Error| {
        let line = e.span().map_or(1, |s| source[..s.start.min(source.len())].matches('\n').count() + 1);
        format!("line {line}: {}", e.message())
    })?;
    let mut out = Texts::new();
    add("", table, &mut out)?;
    Ok(out)
}

/// `pt_br` and `PT-br` are the same language as `pt-BR`.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).all(|(a, b)| a.eq_ignore_ascii_case(&b) || (matches!(a, b'-' | b'_') && matches!(b, b'-' | b'_')))
}

/// `pt` of `pt-BR`.
fn base(locale: &str) -> &str {
    locale.split(['-', '_']).next().unwrap_or(locale)
}

#[derive(Default)]
struct Catalog {
    languages: BTreeMap<String, Texts>,
    /// The files read, to see when one changes.
    files: Vec<(PathBuf, Option<SystemTime>)>,
}

fn language_files(dir: &Path) -> Vec<(PathBuf, Option<SystemTime>)> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut files: Vec<_> = entries
        .filter(|e| e.path().extension().is_some_and(|x| x == "toml"))
        .map(|e| (e.path(), e.metadata().and_then(|m| m.modified()).ok()))
        .collect();
    files.sort();
    files
}

impl Catalog {
    fn load(files: Vec<(PathBuf, Option<SystemTime>)>) -> Result<Self> {
        let mut languages = BTreeMap::new();
        for (path, _) in &files {
            let fail = |why: String| Error::internal(format!("{}: {why}", path.display()));
            let source = std::fs::read_to_string(path).map_err(|e| fail(e.to_string()))?;
            let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')) {
                return Err(fail("name the file by its language, like `en.toml` or `pt-BR.toml`".into()));
            }
            languages.insert(name, read(source.trim_start_matches('\u{feff}')).map_err(fail)?);
        }
        Ok(Self { languages, files })
    }
}

/// The languages of an app. An app with a `lang/` folder needs no setup; use
/// this to choose the folder or the default in code:
///
/// ```no_run
/// # use chyabrung_core::prelude::*;
/// # use chyabrung_core::lang::Lang;
/// App::new().lang(Lang::new("lang").locale("ne").fallback("en"));
/// ```
#[derive(Clone)]
pub struct Lang {
    dir: PathBuf,
    default: String,
    fallback: String,
    catalog: Arc<RwLock<Arc<Catalog>>>,
}

impl std::fmt::Debug for Lang {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lang").field("dir", &self.dir).field("locales", &self.locales()).finish_non_exhaustive()
    }
}

impl Default for Lang {
    fn default() -> Self {
        Self::new("lang")
    }
}

impl Lang {
    /// The languages in the folder `dir`, with the default language from
    /// `APP_LOCALE` and the fallback from `APP_FALLBACK_LOCALE`.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            default: env_value("APP_LOCALE").unwrap_or_else(|| "en".into()),
            fallback: env_value("APP_FALLBACK_LOCALE").unwrap_or_else(|| "en".into()),
            catalog: Arc::default(),
        }
    }

    /// The language for visitors whose own is not available.
    pub fn locale(mut self, locale: &str) -> Self {
        self.default = locale.to_string();
        self
    }

    /// The language for texts another one does not have.
    pub fn fallback(mut self, locale: &str) -> Self {
        self.fallback = locale.to_string();
        self
    }

    pub(crate) fn load(&self) -> Result<()> {
        let catalog = Catalog::load(language_files(&self.dir))?;
        *self.catalog.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(catalog);
        Ok(())
    }

    /// In debug builds, read files that changed. One with a mistake is
    /// reported, and the texts from before stay.
    pub(crate) fn refresh(&self) {
        if !cfg!(debug_assertions) || language_files(&self.dir) == self.catalog().files {
            return;
        }
        if let Err(e) = self.load() {
            tracing::error!("{}", e.message());
        }
    }

    fn catalog(&self) -> Arc<Catalog> {
        self.catalog.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The available languages: the files, and the default.
    pub fn locales(&self) -> Vec<String> {
        let mut all: Vec<String> = self.catalog().languages.keys().cloned().collect();
        if !all.iter().any(|l| same(l, &self.default)) {
            all.push(self.default.clone());
            all.sort();
        }
        all
    }

    /// Whether there is any language file.
    pub(crate) fn is_used(&self) -> bool {
        !self.catalog().languages.is_empty()
    }

    /// The available language for `wanted`: the same, or one for another region.
    fn available(&self, wanted: &str) -> Option<String> {
        let all = self.locales();
        let find = |code: &str| all.iter().find(|l| same(l, code)).cloned();
        find(wanted).or_else(|| find(base(wanted))).or_else(|| all.iter().find(|l| same(base(l), base(wanted))).cloned())
    }

    /// The language for a request: chosen before, or asked for by the browser.
    pub(crate) fn detect(&self, headers: &HeaderMap) -> String {
        if let Some(chosen) = Cookies::from_headers(headers).get(COOKIE).and_then(|c| self.available(c)) {
            return chosen;
        }
        let accept = headers.get(header::ACCEPT_LANGUAGE).and_then(|h| h.to_str().ok()).unwrap_or_default();
        let mut wanted: Vec<(&str, f32)> = accept
            .split(',')
            .filter_map(|part| {
                let mut words = part.split(';').map(str::trim);
                let code = words.next().filter(|c| !c.is_empty())?;
                let q = words.find_map(|w| w.strip_prefix("q=")).map_or(1.0, |q| q.parse().unwrap_or(0.0));
                (q > 0.0).then_some((code, q))
            })
            .collect();
        wanted.sort_by(|a, b| b.1.total_cmp(&a.1));
        wanted.into_iter().find_map(|(code, _)| self.available(code)).unwrap_or_else(|| self.default.clone())
    }

    /// The text of `key`, from the first language that has it, and that language.
    fn find(&self, locale: &str, key: &str, count: Option<i64>) -> Option<(String, String)> {
        let catalog = self.catalog();
        [locale, base(locale), self.fallback.as_str()].into_iter().find_map(|code| {
            let (name, texts) = catalog.languages.iter().find(|(l, _)| same(l, code))?;
            pick(texts, key, name, count).map(|text| (text.clone(), name.clone()))
        })
    }
}

/// The text of `key`, in the form for `count` if it has forms.
fn pick<'a>(texts: &'a Texts, key: &str, locale: &str, count: Option<i64>) -> Option<&'a String> {
    texts.get(key).or_else(|| {
        let n = count?;
        let zero = (n == 0).then(|| texts.get(&format!("{key}.zero"))).flatten();
        zero.or_else(|| texts.get(&format!("{key}.{}", plural(locale, n)))).or_else(|| texts.get(&format!("{key}.other")))
    })
}

/// The plural form of a whole number, as in the Unicode CLDR rules.
fn plural(locale: &str, n: i64) -> &'static str {
    let n = n.unsigned_abs();
    let (ten, hundred) = (n % 10, n % 100);
    match base(locale).to_ascii_lowercase().as_str() {
        "ja" | "zh" | "ko" | "vi" | "th" | "id" | "ms" | "lo" | "my" | "km" | "dz" | "bo" => "other",
        "fr" | "pt" | "hi" | "bn" | "gu" | "kn" | "as" | "fa" | "am" | "zu" | "hy" if n < 2 => "one",
        "ru" | "uk" | "be" => match (ten, hundred) {
            (1, h) if h != 11 => "one",
            (2..=4, h) if !(12..=14).contains(&h) => "few",
            _ => "many",
        },
        "sr" | "hr" | "bs" => match (ten, hundred) {
            (1, h) if h != 11 => "one",
            (2..=4, h) if !(12..=14).contains(&h) => "few",
            _ => "other",
        },
        "pl" => match (n, ten, hundred) {
            (1, ..) => "one",
            (_, 2..=4, h) if !(12..=14).contains(&h) => "few",
            _ => "many",
        },
        "cs" | "sk" => match n {
            1 => "one",
            2..=4 => "few",
            _ => "other",
        },
        "sl" => match hundred {
            1 => "one",
            2 => "two",
            3 | 4 => "few",
            _ => "other",
        },
        "lt" => match (ten, hundred) {
            (_, 11..=19) => "other",
            (1, _) => "one",
            (2..=9, _) => "few",
            _ => "other",
        },
        "lv" => match (ten, hundred) {
            (0, _) | (_, 11..=19) => "zero",
            (1, _) => "one",
            _ => "other",
        },
        "ro" => match (n, hundred) {
            (1, _) => "one",
            (0, _) | (_, 1..=19) => "few",
            _ => "other",
        },
        "ar" => match (n, hundred) {
            (0, _) => "zero",
            (1, _) => "one",
            (2, _) => "two",
            (_, 3..=10) => "few",
            (_, 11..=99) => "many",
            _ => "other",
        },
        "he" if n == 2 => "two",
        _ if n == 1 => "one",
        _ => "other",
    }
}

/// Put the values into `Welcome, {name}!`. Values are never searched for names.
fn fill(text: &str, values: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        let name = rest.find('}').map(|end| &rest[1..end]);
        match name.and_then(|n| values.iter().find(|(k, _)| *k == n.trim()).map(|(_, v)| (n, v))) {
            Some((name, value)) => {
                out.push_str(value);
                rest = &rest[name.len() + 2..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

// ---- the current language ---------------------------------------------------------

fn global() -> &'static RwLock<Option<Lang>> {
    static GLOBAL: RwLock<Option<Lang>> = RwLock::new(None);
    &GLOBAL
}

/// Keep the languages of the app for code outside requests, like jobs.
pub(crate) fn install(lang: &Lang) {
    *global().write().unwrap_or_else(|e| e.into_inner()) = Some(lang.clone());
}

fn current() -> Lang {
    if let Some(app) = current_app() {
        return app.lang.clone();
    }
    if let Some(lang) = global().read().unwrap_or_else(|e| e.into_inner()).clone() {
        return lang;
    }
    let lang = Lang::default();
    if let Err(e) = lang.load() {
        tracing::error!("{}", e.message());
    }
    install(&lang);
    lang
}

/// The language of the current request, set when it starts.
fn of_request() -> Option<Arc<Mutex<String>>> {
    request_local("chy:locale", Arc::default)
}

pub(crate) fn start_request(lang: &Lang, headers: &HeaderMap) {
    if let Some(cell) = of_request() {
        *lock(&cell) = lang.detect(headers);
    }
}

fn lock(cell: &Mutex<String>) -> std::sync::MutexGuard<'_, String> {
    cell.lock().unwrap_or_else(|e| e.into_inner())
}

fn locale_in(lang: &Lang) -> String {
    let cell = SCOPED.try_with(Arc::clone).ok().or_else(of_request);
    cell.map(|c| lock(&c).clone()).filter(|l| !l.is_empty()).unwrap_or_else(|| lang.default.clone())
}

/// The current language, like `en` or `pt-BR`. In views: `{{ locale }}`.
pub fn locale() -> String {
    locale_in(&current())
}

/// Every language of the app.
pub fn locales() -> Vec<String> {
    current().locales()
}

fn known(lang: &Lang, locale: &str) -> Result<String> {
    lang.available(locale).ok_or_else(|| {
        tracing::debug!("no file {}/{locale}.toml", lang.dir.display());
        Error::not_found("This language is not available")
    })
}

/// Use `locale` for the rest of this request, e.g. in a middleware that knows
/// the language of the logged-in user. A `404` when the app does not have it.
pub fn set_locale(locale: &str) -> Result<()> {
    let locale = known(&current(), locale)?;
    crate::view::share("locale", &locale);
    match SCOPED.try_with(Arc::clone).ok().or_else(of_request) {
        Some(cell) => {
            *lock(&cell) = locale;
            Ok(())
        }
        None => Err(Error::internal("`set_locale` works in a request; elsewhere use `lang::with_locale(\"ne\", async { ... })`")),
    }
}

/// The cookie that keeps `locale` for this visitor's next pages. A `404` when
/// the app does not have the language.
///
/// ```
/// # use chyabrung_core::prelude::*;
/// async fn language(Path(locale): Path<String>) -> Result<impl IntoResponse> {
///     Ok((lang::remember(&locale)?, Redirect::to("/")))
/// }
/// ```
pub fn remember(locale: &str) -> Result<Cookie> {
    let locale = known(&current(), locale)?;
    Ok(Cookie::new(COOKIE, locale).path("/").max_age(Duration::from_secs(365 * 24 * 3600)))
}

/// Run `work` in another language, e.g. to write a mail in the language of the
/// person who gets it. A language the app does not have falls back to the default.
///
/// ```
/// # use chyabrung_core::prelude::*;
/// # async fn run() {
/// let subject = lang::with_locale("ne", async { t!("mail.welcome") }).await;
/// # }
/// ```
pub async fn with_locale<F: Future>(locale: &str, work: F) -> F::Output {
    let lang = current();
    let locale = lang.available(locale).unwrap_or_else(|| lang.default.clone());
    SCOPED.scope(Arc::new(Mutex::new(locale)), work).await
}

/// The text of `key` with its values, or `None` when no language has it.
pub fn find(key: &str, values: &[(&str, String)]) -> Option<String> {
    let count = values.iter().find(|(k, _)| *k == "count").and_then(|(_, v)| v.parse().ok());
    let lang = current();
    let locale = locale_in(&lang);
    let text = match lang.find(&locale, key, count) {
        Some((text, _)) => Cow::Owned(text),
        None => Cow::Borrowed(pick(built_in(), key, "en", count)?.as_str()),
    };
    Some(fill(&text, values))
}

/// The text of `key` in the current language; [`t!`](crate::t) is the short
/// way to call this. A key no language has is returned as it is.
pub fn translate(key: &str, values: &[(&str, String)]) -> String {
    find(key, values).unwrap_or_else(|| {
        tracing::warn!("no language has a text for `{key}`: add it to lang/{}.toml", locale());
        key.to_string()
    })
}

/// The text of a key in the visitor's language: `t!("welcome")`, or with
/// values `t!("welcome", name = user.name)`. `count` chooses the plural form.
/// See [`lang`](crate::lang).
#[macro_export]
macro_rules! t {
    ($key:expr $(, $name:ident = $value:expr)* $(,)?) => {
        $crate::lang::translate(::core::convert::AsRef::<str>::as_ref(&$key), &[$((stringify!($name), ::std::string::ToString::to_string(&$value))),*])
    };
}

/// Tell browsers and caches that the answer depends on the language.
pub(crate) fn mark(lang: &Lang, res: &mut Response) {
    let kind = res.headers().get(header::CONTENT_TYPE).and_then(|h| h.to_str().ok()).unwrap_or_default();
    if !(kind.starts_with("text/html") || kind.starts_with("application/json")) || lang.locales().len() < 2 {
        return;
    }
    res.headers_mut().append(header::VARY, HeaderValue::from_static("Accept-Language, Cookie"));
    if let Ok(value) = HeaderValue::from_str(&locale_in(lang)) {
        res.headers_mut().entry(header::CONTENT_LANGUAGE).or_insert(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lang(files: &[(&str, &str)]) -> (tempfile::TempDir, Lang) {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in files {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        let lang = Lang { dir: dir.path().into(), default: "en".into(), fallback: "en".into(), catalog: Arc::default() };
        (dir, lang)
    }

    fn headers(accept: &str, cookie: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(header::ACCEPT_LANGUAGE, accept.parse().unwrap());
        h.insert(header::COOKIE, format!("{COOKIE}={cookie}").parse().unwrap());
        h
    }

    #[test]
    fn chooses_the_language_of_the_visitor() {
        let (_dir, lang) = lang(&[("en.toml", ""), ("ne.toml", ""), ("pt-BR.toml", ""), ("de.toml", "")]);
        lang.load().unwrap();
        for (accept, cookie, want) in [
            ("", "", "en"),
            ("ne", "", "ne"),
            ("ne-NP,en;q=0.5", "", "ne"),
            ("de;q=0.5, ne;q=0.9", "", "ne"),
            ("ne;q=0, de;q=0.1", "", "de"),
            ("pt-br", "", "pt-BR"),
            ("pt-PT", "", "pt-BR"),
            ("xx, *", "", "en"),
            ("ne", "de", "de"),
            ("ne", "../../etc", "ne"),
        ] {
            assert_eq!(lang.detect(&headers(accept, cookie)), want, "{accept} / {cookie}");
        }
    }

    #[test]
    fn finds_texts_and_plural_forms() {
        let items = "[cart]\nitems = { zero = \"none\", one = \"one\", other = \"{count} items\" }\nonly_en = \"x\"";
        let (_dir, lang) = lang(&[("en.toml", items), ("ru.toml", "[cart]\nitems = { one = \"1\", few = \"2\", many = \"5\" }"), ("de-AT.toml", ""), ("de.toml", "a = \"b\"")]);
        lang.load().unwrap();
        let text = |locale: &str, key: &str, n| lang.find(locale, key, n).map(|(t, _)| t);
        assert_eq!(text("en", "cart.items", Some(0)).unwrap(), "none");
        assert_eq!(text("en", "cart.items", Some(1)).unwrap(), "one");
        assert_eq!(text("en", "cart.items", Some(7)).unwrap(), "{count} items");
        assert_eq!(text("ru", "cart.items", Some(22)).unwrap(), "2");
        assert_eq!(text("ru", "cart.items", Some(12)).unwrap(), "5");
        assert_eq!(text("ru", "cart.only_en", None).unwrap(), "x");
        assert_eq!(text("de-AT", "a", None).unwrap(), "b");
        assert_eq!(text("en", "cart", None), None);
    }

    #[test]
    fn values_are_put_in_once() {
        let v = [("name", "{other}".to_string()), ("other", "x".to_string())];
        assert_eq!(fill("{name} {other} {missing} { open", &v), "{other} x {missing} { open");
    }

    #[test]
    fn mistakes_name_the_file_and_line() {
        let (_dir, lang) = lang(&[("en.toml", "a = \"b\"\nc = oops")]);
        let e = lang.load().unwrap_err();
        assert!(e.message().contains("en.toml: line 2"), "{}", e.message());
        std::fs::write(lang.dir.join("en.toml"), "a = 1").unwrap();
        assert!(lang.load().unwrap_err().message().contains("`a` must be a text"));
    }

    #[test]
    fn plural_forms() {
        for (l, n, want) in [("en", 1, "one"), ("ne", 2, "other"), ("ja", 1, "other"), ("fr", 0, "one"), ("fr", 2, "other"), ("pl", 22, "few"), ("pl", 21, "many"), ("ar", 103, "few"), ("ar", 100, "other"), ("cs", 3, "few"), ("he", 2, "two")] {
            assert_eq!(plural(l, n), want, "{l} {n}");
        }
    }

    #[test]
    fn built_in_texts_are_valid() {
        assert!(read(ENGLISH).unwrap().len() > 30);
    }
}
