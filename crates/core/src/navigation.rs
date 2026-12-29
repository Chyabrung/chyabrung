//! Moving between pages without full page loads: the browser script, the
//! marks it looks for, and redirects it can follow.

use crate::body::Body;
use crate::dev_page::escape;
use crate::middleware::Next;
use crate::request::{Request, RequestExt};
use crate::response::Response;
use futures_util::future::BoxFuture;
use http::{HeaderValue, Method, StatusCode};

/// Starts Rust scripts and moves between pages without full page loads.
pub(crate) const BROWSER_JS: &str = include_str!("browser.js");
/// Where [`BROWSER_JS`] is served.
pub(crate) const BROWSER_JS_PATH: &str = "/_chy/app.js";

/// The script tags before `</body>`: navigation, Rust scripts and, under
/// `chy dev`, live reload.
fn scripts() -> String {
    format!("<script defer src=\"{BROWSER_JS_PATH}?v={}\"></script>{}", env!("CARGO_PKG_VERSION"), live_reload())
}

/// Under `chy dev`, the script that reloads the page after a change.
pub(crate) fn live_reload() -> String {
    let Ok(url) = std::env::var("CHY_LIVE_RELOAD") else { return String::new() };
    format!("<script>(function(){{var s=new EventSource('{}');s.onmessage=function(){{location.reload()}};}})();</script>", escape(&url))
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

/// Add the marks and script tags to a whole HTML page. Parts of a page
/// (without `<body>`) are returned as they are.
pub(crate) fn enhance(html: String) -> String {
    let Some(start) = body_start(&html) else { return html };
    let Some(end) = html.to_ascii_lowercase().rfind("</body").filter(|&e| e >= start) else { return html };
    format!("{}<!--chy:body-->{}<!--chy:end-->{}{}", &html[..start], &html[start..end], scripts(), &html[end..])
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
}
