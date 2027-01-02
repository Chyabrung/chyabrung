//! What search engines and link previews read: `{{ seo() }}` in the `<head>`
//! of a layout, `sitemap.xml` and `robots.txt`. `chy add seo` sets it up.
//!
//! ```
//! # use chyabrung_core::prelude::*;
//! async fn show() -> View {
//!     view("posts.show", ()).seo("Red shoes", "Handmade in Nepal", "/assets/shoes.jpg")
//! }
//!
//! fn routes(route: &mut Route) {
//!     route.get("/robots.txt", seo::robots);
//!     route.get("/sitemap.xml", sitemap);
//! }
//!
//! async fn sitemap() -> Sitemap {
//!     let mut map = Sitemap::new();
//!     map.add("/");
//!     map.add_changed("/posts/red-shoes", "2024-05-01T10:00:00Z");
//!     map
//! }
//! ```
//!
//! Addresses start with `APP_URL`. Without it, development uses the address
//! in the browser.

use crate::config::{self, env_value};
use crate::dev_page::escape;
use crate::error::Error;
use crate::response::{IntoResponse, Response, ResponseExt};
use crate::view::Value;
use std::fmt::Write;

/// Search engines read no more addresses from one sitemap.
const MOST_PAGES: usize = 50_000;

/// Where the app is, without a `/` at the end.
#[doc(hidden)]
pub fn site_url() -> Option<String> {
    let given = env_value("APP_URL").map(|url| url.trim().trim_end_matches('/').to_string()).filter(|url| !url.is_empty());
    let given = given.map(|url| match crate::tenant::current() {
        Some(tenant) => of_tenant(&url, &tenant),
        None => url,
    });
    // Anybody can send any host, so it is not used for a real site.
    let found = given.or_else(|| config::is_local().then(|| crate::view::request_origin().unwrap_or_else(|| "http://localhost".into())));
    if found.is_none() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!("APP_URL is not set: pages have no canonical address. Set it to the address of the site, e.g. https://example.com"));
    }
    found
}

/// The site of a tenant: `https://example.com` becomes `https://acme.example.com`.
fn of_tenant(url: &str, tenant: &crate::tenant::Current) -> String {
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_string() };
    let (address, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let (host, port) = address.split_at(address.rfind(':').unwrap_or(address.len()));
    let host = tenant.host.clone().unwrap_or_else(|| format!("{}.{}", tenant.slug, host.trim_start_matches("www.")));
    format!("{scheme}://{host}{port}{path}")
}

/// The full address of a page, for a link in an email:
/// `absolute_url("/orders/7")?` is `https://example.com/orders/7`.
///
/// It starts with `APP_URL`, never with the host a visitor sent: anybody can
/// send any host. Without `APP_URL` it only works on your own computer. For a
/// tenant it is the address of that tenant: `https://acme.example.com/orders/7`.
pub fn absolute_url(path: &str) -> crate::Result<String> {
    let site = site_url().ok_or_else(|| {
        crate::Error::internal("Links in emails need the address of your site: set APP_URL in .env, e.g. APP_URL=https://example.com")
    })?;
    Ok(full_url(&site, path))
}

fn full_url(site: &str, url: &str) -> String {
    if url.starts_with("http://") || url.starts_with("https://") {
        url.to_string()
    } else {
        format!("{site}/{}", url.trim_start_matches('/'))
    }
}

/// One line of at most 160 letters, cut after a word. Search engines show no more.
fn short(text: &str) -> String {
    const MOST: usize = 160;
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= MOST {
        return text;
    }
    let cut: String = text.chars().take(MOST - 1).collect();
    let end = cut.rfind(' ').unwrap_or(cut.len());
    format!("{}…", cut[..end].trim_end_matches([',', '.', ';', ':', ' ']))
}

/// What is known about a page.
#[derive(Default)]
pub(crate) struct Page {
    pub title: Option<String>,
    pub description: Option<String>,
    pub image: Option<String>,
    /// Its address, when it is not the current one.
    pub canonical: Option<String>,
    pub hidden: bool,
    /// The current address: the path, with `?page=` from the second page on.
    pub address: String,
}

/// The tags for the `<head>`.
pub(crate) fn tags(page: &Page) -> String {
    let mut out = String::new();
    let mut tag = |kind: &str, name: &str, value: &str| {
        if !value.is_empty() {
            let _ = writeln!(out, "<meta {kind}=\"{name}\" content=\"{}\">", escape(value));
        }
    };
    let site = site_url();
    let description = page.description.as_deref().map(short).unwrap_or_default();
    let title = page.title.as_deref().unwrap_or_default();
    let image = page.image.as_deref().filter(|url| !url.is_empty());
    let image = image.and_then(|url| if url.contains("://") { Some(url.to_string()) } else { Some(full_url(site.as_deref()?, url)) });
    let address = site.as_deref().map(|site| full_url(site, page.canonical.as_deref().unwrap_or(&page.address)));
    tag("name", "description", &description);
    if page.hidden {
        tag("name", "robots", "noindex");
    }
    tag("property", "og:type", "website");
    tag("property", "og:site_name", &env_value("APP_NAME").unwrap_or_default());
    tag("property", "og:title", title);
    tag("property", "og:description", &description);
    tag("property", "og:url", address.as_deref().unwrap_or_default());
    tag("property", "og:image", image.as_deref().unwrap_or_default());
    tag("name", "twitter:card", if image.is_some() { "summary_large_image" } else { "summary" });
    if let (Some(address), false) = (address, page.hidden) {
        let _ = writeln!(out, "<link rel=\"canonical\" href=\"{}\">", escape(&address));
    }
    out
}

/// `robots.txt`: `route.get("/robots.txt", seo::robots)`. In production it
/// allows every page and names the sitemap. Elsewhere it asks search engines
/// to stay away, so that a test site is not found.
pub async fn robots() -> Response {
    let text = match (config::is_production(), site_url()) {
        (false, _) => "User-agent: *\nDisallow: /\n".to_string(),
        (true, None) => "User-agent: *\nAllow: /\n".to_string(),
        (true, Some(site)) => format!("User-agent: *\nAllow: /\n\nSitemap: {site}/sitemap.xml\n"),
    };
    text.into_response()
}

/// `sitemap.xml`: the pages search engines should know. See [`crate::seo`].
#[derive(Debug, Clone, Default)]
pub struct Sitemap {
    pages: Vec<(String, Option<String>)>,
}

impl Sitemap {
    /// Without pages.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a page: `map.add("/about")`.
    pub fn add(&mut self, path: impl AsRef<str>) -> &mut Self {
        self.pages.push((path.as_ref().to_string(), None));
        self
    }

    /// Add a page and when it was changed:
    /// `map.add_changed(format!("/posts/{}", post.slug), post.updated_at)`.
    pub fn add_changed(&mut self, path: impl AsRef<str>, changed: impl serde::Serialize) -> &mut Self {
        let changed = crate::view::day_of(&Value::from_serialize(&changed));
        self.pages.push((path.as_ref().to_string(), changed));
        self
    }
}

impl IntoResponse for Sitemap {
    fn into_response(self) -> Response {
        let Some(site) = site_url() else {
            return Error::internal("The sitemap needs the address of the site: set APP_URL, e.g. APP_URL=https://example.com").into_response();
        };
        if self.pages.len() > MOST_PAGES {
            tracing::warn!("the sitemap has {} pages, but search engines read only the first {MOST_PAGES}", self.pages.len());
        }
        let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n");
        for (path, changed) in self.pages.iter().take(MOST_PAGES) {
            let _ = write!(xml, "<url><loc>{}</loc>", escape(&encode(&full_url(&site, path))));
            if let Some(day) = changed {
                let _ = write!(xml, "<lastmod>{day}</lastmod>");
            }
            xml.push_str("</url>\n");
        }
        xml.push_str("</urlset>\n");
        xml.into_response().with_header("content-type", "application/xml; charset=utf-8")
    }
}

/// Letters like `é` and spaces, as they are written in an address.
fn encode(url: &str) -> String {
    const SET: &percent_encoding::AsciiSet = &percent_encoding::CONTROLS.add(b' ').add(b'"').add(b'<').add(b'>');
    percent_encoding::utf8_percent_encode(url, SET).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tenant_has_its_own_address() {
        let tenant = |host: Option<&str>| crate::tenant::Current { id: "1".into(), slug: "acme".into(), host: host.map(str::to_owned), own_database: false };
        assert_eq!(of_tenant("https://example.com", &tenant(Some("acme.example.com"))), "https://acme.example.com");
        assert_eq!(of_tenant("http://localhost:2007", &tenant(Some("acme.localhost"))), "http://acme.localhost:2007");
        assert_eq!(of_tenant("https://www.example.com/app", &tenant(None)), "https://acme.example.com/app");
    }

    #[test]
    fn descriptions_are_short() {
        assert_eq!(short(" a\n  b "), "a b");
        let long = short(&"नमस्ते word, ".repeat(40));
        assert!(long.chars().count() <= 160 && long.ends_with("word…"), "{long}");
        assert_eq!(short(&"x".repeat(300)).chars().count(), 160);
    }

    #[test]
    fn urls() {
        assert_eq!(full_url("https://a.b", "/x"), "https://a.b/x");
        assert_eq!(full_url("https://a.b", "x"), "https://a.b/x");
        assert_eq!(full_url("https://a.b", "https://cdn/x"), "https://cdn/x");
        assert_eq!(encode("https://a.b/café à"), "https://a.b/caf%C3%A9%20%C3%A0");
    }
}
