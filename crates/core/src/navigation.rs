//! Moving between pages without full page loads: the browser script, the
//! marks it looks for, and redirects it can follow.

use crate::body::Body;
use crate::dev_page::escape;
use crate::middleware::Next;
use crate::request::{Request, RequestExt};
use crate::response::{Html, IntoResponse, Response};
use futures_util::future::BoxFuture;
use futures_util::StreamExt;
use http::{HeaderValue, Method, StatusCode};
use regex::Regex;
use std::sync::OnceLock;

/// Starts Rust scripts and moves between pages without full page loads.
pub(crate) const BROWSER_JS: &str = include_str!("browser.js");
/// Where [`BROWSER_JS`] is served.
pub(crate) const BROWSER_JS_PATH: &str = "/_chy/app.js";

/// Shows the offline page of an app that can be installed.
const WORKER_JS: &str = include_str!("sw.js");
/// Where [`WORKER_JS`] is served.
pub(crate) const WORKER_JS_PATH: &str = "/_chy/sw.js";
/// Where the offline page is served.
pub(crate) const OFFLINE_PATH: &str = "/_chy/offline";

/// The script tags before `</body>`: navigation, Rust scripts and, under
/// `chy dev`, live reload.
fn scripts(when: &str) -> String {
    format!("<script{when} src=\"{BROWSER_JS_PATH}?v={}\"></script>{}", env!("CARGO_PKG_VERSION"), live_reload())
}

/// Under `chy dev`, the script that reloads the page after a change.
pub(crate) fn live_reload() -> String {
    let Ok(url) = std::env::var("CHY_LIVE_RELOAD") else { return String::new() };
    format!("<script>{}</script>", include_str!("dev.js").replace("RELOAD_URL", &escape(&url)))
}

/// Under `chy dev`, the script before the content, for [`live_reload`].
fn live_start() -> String {
    if std::env::var_os("CHY_LIVE_RELOAD").is_none() {
        return String::new();
    }
    format!("<script>{}</script>", include_str!("dev_start.js"))
}

/// The end of the `<body ...>` tag.
fn body_start(html: &str) -> Option<usize> {
    let bytes = html.as_bytes();
    let open = (0..bytes.len().saturating_sub(5)).find(|&i| {
        bytes[i] == b'<' && bytes[i + 1..i + 5].eq_ignore_ascii_case(b"body") && matches!(bytes[i + 5], b'>' | b' ' | b'\t' | b'\r' | b'\n')
    })?;
    let mut quote = None;
    for (i, &b) in bytes.iter().enumerate().skip(open + 5) {
        match (quote, b) {
            (None, b'>') => return Some(i + 1),
            (None, b'"' | b'\'') => quote = Some(b),
            (Some(q), b) if q == b => quote = None,
            _ => {}
        }
    }
    None
}

/// Add file versions to links, and the marks and script tags to a whole HTML
/// page. Parts of a page (without `<body>`) get the versions only.
pub(crate) fn enhance(html: String) -> String {
    let (page, end) = enhance_with(html, " defer");
    page + &end
}

/// The page up to `</body>`, and the rest.
fn enhance_with(html: String, when: &str) -> (String, String) {
    let html = crate::static_files::version_links(html);
    let Some(start) = body_start(&html) else { return (html, String::new()) };
    let Some(end) = html.to_ascii_lowercase().rfind("</body").filter(|&e| e >= start) else { return (html, String::new()) };
    let toasts = crate::view::toasts();
    let page = format!("{}{}<!--chy:body-->{}{toasts}<!--chy:end-->{}", &html[..start], live_start(), &html[start..end], scripts(when));
    (page, html[end..].to_string())
}

/// A part of a page that is sent when it is ready.
pub(crate) type Later = (String, BoxFuture<'static, crate::Result<crate::view::View>>);

/// Send a page at once, and its later parts in the same answer.
pub(crate) fn stream(html: String, parts: Vec<Later>) -> Response {
    for (name, _) in &parts {
        if !html.contains(&format!("data-later=\"{}\"", escape(name))) {
            tracing::warn!("the view has no element with data-later=\"{name}\" for `.later(\"{name}\", ...)`");
        }
    }
    // Neither `defer` nor `async`: the script has to run before the last part
    // has arrived, and Safari loads `async` scripts after the whole page.
    let (page, end) = enhance_with(html, "");
    let parts: futures_util::stream::FuturesUnordered<_> = parts
        .into_iter()
        .map(|(name, part)| {
            let html = async move { part.await.and_then(|view| view.render()).map(crate::static_files::version_links) };
            let html = crate::task::Context::capture().scope(html);
            async move {
                let (error, html) = match html.await {
                    Ok(html) => ("", html),
                    Err(e) => {
                        tracing::error!("the later part `{name}` failed: {}", e.message());
                        let shown = if crate::config::is_dev() { format!("<pre>{}</pre>", escape(e.message())) } else { String::new() };
                        (" data-error", shown)
                    }
                };
                format!("<template data-later=\"{}\"{error}>{html}</template><!--chy:next-->", escape(&name))
            }
        })
        .collect();
    let once = |text: String| futures_util::stream::iter([text]);
    let all = once(page + "<!--chy:later-->").chain(parts).chain(once(end));
    let mut res = Html(String::new()).into_response();
    *res.body_mut() = Body::from_stream(all.map(|text| Ok::<_, std::convert::Infallible>(bytes::Bytes::from(text))));
    let headers = res.headers_mut();
    headers.remove(http::header::CONTENT_LENGTH);
    headers.insert("x-chy-later", HeaderValue::from_static("1"));
    // Nginx would wait for the whole answer.
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    res
}

/// Mark the `content` block of a layout, so that `browser.js` can replace it
/// and leave the layout as it is.
pub(crate) fn mark_content(source: String, name: &str) -> String {
    static TAG: OnceLock<Option<Regex>> = OnceLock::new();
    let tag = TAG.get_or_init(|| Regex::new(r"\{%[-+]?\s*(block|endblock)\b\s*(\w*)[^%]*%\}").ok());
    let (Some(tag), Some(body)) = (tag, body_start(&source)) else { return source };
    let mut depth = 0;
    let mut start = None;
    for found in tag.captures_iter(&source) {
        let (Some(all), opens) = (found.get(0), &found[1] == "block") else { continue };
        match start {
            None if opens && &found[2] == "content" && all.start() >= body => {
                start = Some(all.start());
                depth = 1;
            }
            None => {}
            Some(start) => {
                depth += if opens { 1 } else { -1 };
                if depth == 0 {
                    let (from, to) = (start, all.end());
                    return format!("{}<!--chy:content {name}-->{}<!--/chy:content-->{}", &source[..from], &source[from..to], &source[to..]);
                }
            }
        }
    }
    source
}

pub(crate) fn worker_js() -> Response {
    let mut res = Response::new(Body::from(WORKER_JS.replace("VERSION", env!("CARGO_PKG_VERSION"))));
    let headers = res.headers_mut();
    headers.insert(http::header::CONTENT_TYPE, HeaderValue::from_static("text/javascript; charset=utf-8"));
    headers.insert(http::header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    headers.insert("service-worker-allowed", HeaderValue::from_static("/"));
    res
}

/// The view `offline`, or a short page when the app has none.
pub(crate) fn offline_page() -> Response {
    let own = crate::extract::state::current_app().filter(|app| app.views.exists("offline"));
    match own {
        Some(_) => crate::view::view("offline", ()).into_response(),
        None => Html("<!doctype html><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>Offline</title><body style=\"font:1rem system-ui;text-align:center;padding:4rem 1rem\"><h1>You are offline</h1><p>Check your connection and try again.</p></body>").into_response(),
    }
}

pub(crate) fn browser_js() -> Response {
    let mut res = Response::new(Body::from(BROWSER_JS));
    let headers = res.headers_mut();
    headers.insert(http::header::CONTENT_TYPE, HeaderValue::from_static("text/javascript; charset=utf-8"));
    headers.insert(http::header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
    res
}

/// The browser follows redirects by itself and cannot follow them to other
/// sites, so `browser.js` gets the address in a header and goes there.
pub(crate) fn redirects_for_navigation(req: Request, next: Next) -> BoxFuture<'static, Response> {
    Box::pin(async move {
        let navigating = req.header("x-chy-nav").is_some();
        let get = req.method() == Method::GET;
        let mut res = next(req).await;
        // 307 and 308 repeat a POST, which only the browser can do.
        let repeats = matches!(res.status(), StatusCode::TEMPORARY_REDIRECT | StatusCode::PERMANENT_REDIRECT);
        if navigating && res.status().is_redirection() && (get || !repeats) {
            if let Some(to) = res.headers_mut().remove(http::header::LOCATION) {
                *res.status_mut() = StatusCode::NO_CONTENT;
                res.headers_mut().insert("x-chy-location", to);
            }
        }
        res
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_the_body() {
        let html = enhance("<html><body class=\"a>b\" id=x><p>Hi</p></BODY></html>".into());
        assert!(html.starts_with("<html><body class=\"a>b\" id=x><!--chy:body--><p>Hi</p><!--chy:end--><script defer src=\"/_chy/app.js"), "{html}");
        assert!(html.ends_with("</BODY></html>"));
        assert_eq!(enhance("<p>part</p>".into()), "<p>part</p>");
    }

    #[test]
    fn marks_the_content_of_a_layout() {
        let layout = "<title>{% block content %}t{% endblock %}</title><body>{% block nav %}{% endblock %}<main>{%- block content -%}a{% block b %}{% endblock %}c{% endblock content %}</main></body>";
        let html = mark_content(layout.into(), "layouts.app");
        assert!(html.contains("<main><!--chy:content layouts.app-->{%- block content -%}a{% block b %}{% endblock %}c{% endblock content %}<!--/chy:content--></main>"), "{html}");
        assert_eq!(html.matches("chy:content").count(), 2);
        for other in ["{% block content %}x{% endblock %}", "<body>{% block main %}x{% endblock %}</body>", "<body>{% block content %}x</body>"] {
            assert_eq!(mark_content(other.into(), "a"), other);
        }
    }
}
