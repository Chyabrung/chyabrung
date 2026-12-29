//! The HTML document shell around rendered pages.

use crate::pages::Meta;
use chyabrung_core::dev_page::escape;
use leptos::prelude::*;

/// Starts islands and moves between pages without full page loads.
pub(crate) const BROWSER_JS: &str = include_str!("browser.js");
/// Where [`BROWSER_JS`] is served.
pub(crate) const BROWSER_JS_PATH: &str = "/_chy/app.js";

/// Marks where a layout's children start, so `browser.js` can replace them.
pub(crate) fn slot_start(key: &str) -> String {
    format!("<!--chy:slot {}-->", key.replace("--", "__").replace('>', "_"))
}
/// Marks where a layout's children end.
pub(crate) const SLOT_END: &str = "<!--chy:end-->";

/// Render a view to an HTML string inside a fresh reactive owner.
pub fn render_to_string(f: impl FnOnce() -> AnyView) -> String {
    let owner = Owner::new();
    owner.with(|| f().to_html())
}

/// The `<html>` document wrapping every page: title, meta tags,
/// stylesheets, scripts, hydration and (in dev) live reload.
#[derive(Debug, Clone)]
pub struct Document {
    /// `<html lang>`.
    pub lang: String,
    /// Default title (pages override with `cx.title(...)`).
    pub title: String,
    /// Title template; `%s` is replaced by the page title.
    pub title_template: String,
    /// Extra raw HTML for `<head>`.
    pub head: Vec<String>,
    /// Stylesheet URLs.
    pub stylesheets: Vec<String>,
    /// Script URLs (deferred).
    pub scripts: Vec<String>,
    /// URL of the wasm-bindgen JS module for islands hydration (e.g. `/pkg/app.js`).
    pub hydrate: Option<String>,
    /// Move between pages without full page loads (on by default).
    pub navigation: bool,
    /// `<body class>`.
    pub body_class: String,
}

impl Default for Document {
    fn default() -> Self {
        let mut stylesheets = Vec::new();
        if std::path::Path::new("public/app.css").exists() {
            stylesheets.push("/assets/app.css".to_string());
        }
        let hydrate = std::path::Path::new("dist/pkg/app.js").exists().then(|| "/pkg/app.js".to_string());
        Self {
            lang: "en".into(),
            title: "Chyabrung".into(),
            title_template: "%s".into(),
            head: Vec::new(),
            stylesheets,
            scripts: Vec::new(),
            hydrate,
            navigation: true,
            body_class: String::new(),
        }
    }
}

impl Document {
    /// A document with defaults (auto-detects `public/app.css` and `dist/pkg/app.js`).
    pub fn new() -> Self {
        Self::default()
    }
    /// Set the default title.
    pub fn title(mut self, t: impl Into<String>) -> Self {
        self.title = t.into();
        self
    }
    /// Set a title template like `"%s · My App"`.
    pub fn title_template(mut self, t: impl Into<String>) -> Self {
        self.title_template = t.into();
        self
    }
    /// Add a stylesheet.
    pub fn stylesheet(mut self, href: impl Into<String>) -> Self {
        self.stylesheets.push(href.into());
        self
    }
    /// Add a script.
    pub fn script(mut self, src: impl Into<String>) -> Self {
        self.scripts.push(src.into());
        self
    }
    /// Add raw HTML to `<head>`.
    pub fn head(mut self, html: impl Into<String>) -> Self {
        self.head.push(html.into());
        self
    }
    /// Enable islands hydration with the wasm-bindgen module at `js`.
    pub fn hydrate(mut self, js: impl Into<String>) -> Self {
        self.hydrate = Some(js.into());
        self
    }
    /// Turn off (`false`) moving between pages without full page loads.
    /// For a single link or form, add the `data-reload` attribute instead.
    pub fn navigation(mut self, on: bool) -> Self {
        self.navigation = on;
        self
    }
    /// Set the body class.
    pub fn body_class(mut self, c: impl Into<String>) -> Self {
        self.body_class = c.into();
        self
    }

    /// Everything up to and including `<body>`.
    pub(crate) fn open(&self, meta: &Meta) -> String {
        let title = match &meta.title {
            Some(t) => self.title_template.replace("%s", t),
            None => self.title.clone(),
        };
        let mut h = String::with_capacity(1024);
        h.push_str("<!doctype html><html lang=\"");
        h.push_str(&escape(&self.lang));
        h.push_str("\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">");
        h.push_str(&format!("<title>{}</title>", escape(&title)));
        for (name, content) in &meta.meta {
            h.push_str(&format!("<meta name=\"{}\" content=\"{}\">", escape(name), escape(content)));
        }
        for s in &self.stylesheets {
            h.push_str(&format!("<link rel=\"stylesheet\" href=\"{}\">", escape(s)));
        }
        for x in &self.head {
            h.push_str(x);
        }
        h.push_str("</head><body");
        if !self.body_class.is_empty() {
            h.push_str(&format!(" class=\"{}\"", escape(&self.body_class)));
        }
        h.push('>');
        h.push_str(&slot_start("body"));
        h
    }

    /// The end of the page's content, scripts and closing tags.
    pub(crate) fn end(&self) -> String {
        format!("{SLOT_END}{}", self.close())
    }

    /// Scripts and closing tags.
    pub(crate) fn close(&self) -> String {
        let mut h = String::new();
        for s in &self.scripts {
            h.push_str(&format!("<script defer src=\"{}\"></script>", escape(s)));
        }
        if self.navigation || self.hydrate.is_some() {
            h.push_str(&format!("<script defer src=\"{BROWSER_JS_PATH}?v={}\"", env!("CARGO_PKG_VERSION")));
            if self.navigation {
                h.push_str(" data-nav");
            }
            if let Some(js) = &self.hydrate {
                h.push_str(&format!(" data-islands=\"{}\"", escape(js)));
            }
            h.push_str("></script>");
        }
        if let Ok(url) = std::env::var("CHY_LIVE_RELOAD") {
            h.push_str(&format!(
                "<script>(function(){{var s=new EventSource('{}');s.onmessage=function(){{location.reload()}};}})();</script>",
                escape(&url)
            ));
        }
        h.push_str("</body></html>");
        h
    }
}
