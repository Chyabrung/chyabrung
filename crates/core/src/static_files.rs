//! Static file serving with ETag / Last-Modified caching and traversal protection.

use crate::body::Body;
use crate::error::Error;
use crate::handler::Endpoint;
use crate::request::{PathParams, Request};
use crate::response::{IntoResponse, Response};
use crate::router::{join_path, Router};
use bytes::Bytes;
use http::{header, HeaderValue, Method, StatusCode};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;
use tokio::io::AsyncReadExt;

pub(crate) fn register(router: Router, prefix: &str, dir: PathBuf) -> Router {
    let dir = Arc::new(dir);
    let ep = endpoint(dir);
    router
        .endpoint(Some(Method::GET), &join_path(prefix, "/{*chy_static_path}"), ep.clone())
        .endpoint(Some(Method::GET), prefix, ep)
}

fn endpoint(dir: Arc<PathBuf>) -> Endpoint {
    Arc::new(move |req: Request| {
        let dir = dir.clone();
        Box::pin(async move {
            let rel = req
                .extensions()
                .get::<PathParams>()
                .and_then(|p| p.get("chy_static_path"))
                .unwrap_or("")
                .to_string();
            serve_file(&dir, &rel, req.headers()).await
        })
    })
}

/// Resolve `rel` inside `root`, rejecting traversal attempts.
pub fn safe_join(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut out = root.to_path_buf();
    for seg in rel.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg.contains('\\') || seg.contains(':') || seg.contains('\0') {
            return None;
        }
        out.push(seg);
    }
    Some(out)
}

/// Extensions (lower-case, without the dot) that browsers run as a page or
/// script when opened directly. Uploaded files with these extensions could
/// run JavaScript on your domain.
pub fn is_active_extension(ext: &str) -> bool {
    matches!(
        ext,
        "html" | "htm" | "xhtml" | "xht" | "shtml" | "svg" | "svgz" | "xml" | "xsl" | "xslt" | "js" | "mjs" | "cjs"
            | "wasm" | "swf" | "hta" | "mht" | "mhtml"
    )
}

/// Whether a request path touches a hidden file or folder (`.env`, `.git/`...).
/// `.well-known/` stays reachable for ACME challenges and `security.txt`.
fn is_hidden(rel: &str) -> bool {
    rel.split('/').any(|seg| seg.starts_with('.') && seg != "." && seg != ".well-known")
}

/// Serve a single file from `root` (used by the router and by SSG output).
/// Hidden files and folders are never served.
pub async fn serve_file(root: &Path, rel: &str, headers: &http::HeaderMap) -> Response {
    if is_hidden(rel) {
        return Error::not_found("File not found").into_response();
    }
    let Some(mut path) = safe_join(root, rel) else {
        return Error::not_found("File not found").into_response();
    };
    let mut meta = match tokio::fs::metadata(&path).await {
        Ok(m) => m,
        Err(_) => return Error::not_found(format!("File not found: /{rel}")).into_response(),
    };
    if meta.is_dir() {
        path.push("index.html");
        meta = match tokio::fs::metadata(&path).await {
            Ok(m) => m,
            Err(_) => return Error::not_found("File not found").into_response(),
        };
    }
    let mtime = meta.modified().ok();
    let secs = mtime.and_then(|m| m.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
    let etag = format!("\"{:x}-{:x}\"", meta.len(), secs);
    let not_modified = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(',').any(|t| t.trim() == etag || t.trim() == "*"))
        .unwrap_or(false)
        || match (headers.get(header::IF_MODIFIED_SINCE).and_then(|v| v.to_str().ok()), mtime) {
            (Some(since), Some(m)) if !headers.contains_key(header::IF_NONE_MATCH) => httpdate::parse_http_date(since)
                .map(|s| m.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs()) <= s.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs()))
                .unwrap_or(false),
            _ => false,
        };
    let mut res = if not_modified {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        match tokio::fs::File::open(&path).await {
            Ok(file) => Response::new(file_body(file)),
            Err(_) => return Error::not_found("File not found").into_response(),
        }
    };
    let mime = mime_guess::from_path(&path).first_or_octet_stream();
    let h = res.headers_mut();
    if let Ok(v) = HeaderValue::from_str(mime.as_ref()) {
        h.insert(header::CONTENT_TYPE, v);
    }
    if !not_modified {
        h.insert(header::CONTENT_LENGTH, HeaderValue::from(meta.len()));
    }
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, v);
    }
    if let Some(m) = mtime {
        if let Ok(v) = HeaderValue::from_str(&httpdate::fmt_http_date(m)) {
            h.insert(header::LAST_MODIFIED, v);
        }
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
    // Browsers must use the declared type, never guess "this looks like HTML".
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    // SVG and XML opened directly can run scripts; a sandbox stops that and
    // has no effect when they are shown with `<img>`.
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if matches!(ext.as_str(), "svg" | "svgz" | "xml" | "xsl" | "xslt") {
        h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("sandbox"));
    }
    res
}

fn file_body(file: tokio::fs::File) -> Body {
    let stream = futures_util::stream::unfold(Some(file), |state| async move {
        let mut file = state?;
        let mut buf = vec![0u8; 64 * 1024];
        match file.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok::<Bytes, std::io::Error>(Bytes::from(buf)), Some(file)))
            }
            Err(e) => Some((Err(e), None)),
        }
    });
    Body::from_stream(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traversal_rejected() {
        let root = Path::new("/srv/public");
        assert!(safe_join(root, "../etc/passwd").is_none());
        assert!(safe_join(root, "a/../../x").is_none());
        assert!(safe_join(root, "..\\x").is_none());
        assert!(safe_join(root, "css/app.css").is_some());
    }

    #[test]
    fn hidden_files_are_not_served() {
        assert!(is_hidden(".env"));
        assert!(is_hidden(".git/config"));
        assert!(is_hidden("assets/.secret"));
        assert!(!is_hidden(".well-known/security.txt"));
        assert!(!is_hidden("css/app.css"));
    }

    #[tokio::test]
    async fn serve_file_refuses_dotfiles() {
        let dir = std::env::temp_dir().join(format!("chy-static-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(".env"), "SECRET=1").unwrap();
        std::fs::write(dir.join("app.css"), "body{}").unwrap();
        let h = http::HeaderMap::new();
        assert_eq!(serve_file(&dir, ".env", &h).await.status(), StatusCode::NOT_FOUND);
        let css = serve_file(&dir, "app.css", &h).await;
        assert_eq!(css.status(), StatusCode::OK);
        assert_eq!(css.headers()["x-content-type-options"], "nosniff");
        assert!(css.headers().get("content-security-policy").is_none());
        std::fs::write(dir.join("logo.svg"), "<svg/>").unwrap();
        let svg = serve_file(&dir, "logo.svg", &h).await;
        assert_eq!(svg.headers()["content-security-policy"], "sandbox");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
