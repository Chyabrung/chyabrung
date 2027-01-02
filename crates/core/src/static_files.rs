//! Static files: compressed, cached by browsers, and safe from path traversal.
//!
//! Pages link to `/assets/app.css?v=1f0c...`: [`version_links`] adds the
//! fingerprint of the file to the links in every view, so browsers keep a file
//! for a year and still get a changed one at once.

use crate::body::Body;
use crate::error::Error;
use crate::extract::state::{current_app, AppContext};
use crate::handler::Endpoint;
use crate::optimize::{self, compressible, fingerprint, has_version, Effort, Encoding};
use crate::request::{PathParams, Request};
use crate::response::{IntoResponse, Response};
use crate::router::{join_path, Router};
use bytes::Bytes;
use http::{header, HeaderValue, Method, StatusCode};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncReadExt;

pub(crate) fn register(router: Router, prefix: &str, dir: PathBuf) -> Router {
    let dir = Arc::new(dir);
    let ep = endpoint(dir);
    router
        .endpoint(Some(Method::GET), &join_path(prefix, "/{*chy_static_path}"), ep.clone())
        .endpoint(Some(Method::GET), prefix, ep)
}

/// Files whose name changes with their content, so browsers can keep them.
pub(crate) fn register_named_by_content(router: Router, prefix: &str, dir: PathBuf) -> Router {
    let files = endpoint(Arc::new(dir));
    let keep: Endpoint = Arc::new(move |mut req: Request| {
        // A development build compresses slowly, and on one computer it saves nothing.
        if cfg!(debug_assertions) {
            req.headers_mut().remove(header::ACCEPT_ENCODING);
        }
        let answer = files(req);
        Box::pin(async move {
            let mut res = answer.await;
            if res.status().is_success() || res.status() == StatusCode::NOT_MODIFIED {
                res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=31536000, immutable"));
            }
            res
        })
    });
    router.endpoint(Some(Method::GET), &join_path(prefix, "/{*chy_static_path}"), keep)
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
            let version = req.uri().query().and_then(|q| q.split('&').find_map(|p| p.strip_prefix("v="))).map(str::to_owned);
            let (mut res, file) = serve(&dir, &rel, req.headers()).await;
            if let Some(asked) = version.filter(|_| res.status().is_success() || res.status() == StatusCode::NOT_MODIFIED) {
                let same = file.and_then(|(path, stamp)| version_at(&path, stamp)).is_some_and(|v| v == asked);
                // After a deploy an old page can ask for the new file (or the
                // other way around): that answer must not be kept.
                let cache = if same { "public, max-age=31536000, immutable" } else { "no-cache" };
                res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
            }
            res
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
pub(crate) fn is_hidden(rel: &str) -> bool {
    rel.split('/').any(|seg| seg.starts_with('.') && seg != "." && seg != ".well-known")
}

/// The `Content-Type` of a file, from its name.
pub fn content_type(path: &Path) -> mime_guess::Mime {
    mime_guess::from_path(path).first_or_octet_stream()
}

/// Serve a single file from `root` (used by the router and by SSG output).
/// Hidden files and folders are never served.
pub async fn serve_file(root: &Path, rel: &str, headers: &http::HeaderMap) -> Response {
    serve(root, rel, headers).await.0
}

/// The answer, and which file it is about.
async fn serve(root: &Path, rel: &str, headers: &http::HeaderMap) -> (Response, Option<(PathBuf, Stamp)>) {
    let none = |message: String| (Error::not_found(message).into_response(), None);
    if is_hidden(rel) {
        return none("File not found".into());
    }
    let Some(mut path) = safe_join(root, rel) else {
        return none("File not found".into());
    };
    let mut meta = match tokio::fs::metadata(&path).await {
        Ok(m) => m,
        Err(_) => return none(format!("File not found: /{rel}")),
    };
    if meta.is_dir() {
        path.push("index.html");
        meta = match tokio::fs::metadata(&path).await {
            Ok(m) => m,
            Err(_) => return none("File not found".into()),
        };
    }
    let mtime = meta.modified().ok();
    let changed = mtime.and_then(|m| m.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    // Weak (`W/`): the compressed and the plain file share it.
    let etag = format!("W/\"{:x}-{:x}\"", meta.len(), changed);
    let not_modified = has_version(headers, &etag)
        || match (headers.get(header::IF_MODIFIED_SINCE).and_then(|v| v.to_str().ok()), mtime) {
            (Some(since), Some(m)) if !headers.contains_key(header::IF_NONE_MATCH) => httpdate::parse_http_date(since)
                .map(|s| m.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs()) <= s.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs()))
                .unwrap_or(false),
            _ => false,
        };
    let mime = content_type(&path);
    let enabled = current_app().is_none_or(|app| app.settings.compression);
    let can_compress = enabled && meta.len() >= optimize::MIN_SIZE as u64 && compressible(mime.as_ref());
    let mut small = None;
    if let Some(encoding) = Encoding::accepted(headers).filter(|_| can_compress && !not_modified && !headers.contains_key(header::RANGE)) {
        small = compressed(&path, &meta, encoding).await.map(|bytes| (encoding, bytes));
    }
    let length = small.as_ref().map_or(meta.len(), |(_, bytes)| bytes.len() as u64);
    let mut res = if not_modified {
        StatusCode::NOT_MODIFIED.into_response()
    } else if let Some((encoding, bytes)) = small {
        let mut res = Response::new(Body::from(bytes));
        res.headers_mut().insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding.name()));
        res
    } else {
        match whole(&path, &meta).await {
            Ok(body) => Response::new(body),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => return Box::pin(serve(root, rel, headers)).await,
            Err(_) => return none("File not found".into()),
        }
    };
    let h = res.headers_mut();
    if can_compress {
        optimize::vary_on_encoding(h);
    }
    if let Ok(v) = HeaderValue::from_str(mime.as_ref()) {
        h.insert(header::CONTENT_TYPE, v);
    }
    if !not_modified {
        h.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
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
    let res = with_range(res, &path, headers).await;
    let stamp = stamp(&meta);
    (res, Some((path, stamp)))
}

/// The file as it is: a small one from memory, a large one piece by piece.
async fn whole(path: &Path, meta: &std::fs::Metadata) -> std::io::Result<Body> {
    if meta.len() > MAX_SMALL {
        return Ok(file_body(tokio::fs::File::open(path).await?));
    }
    let stamp = stamp(meta);
    if let Some(bytes) = files().get(path, stamp).and_then(|k| k.plain.clone()) {
        return Ok(Body::from(bytes));
    }
    let bytes = Bytes::from(tokio::fs::read(path).await?);
    if bytes.len() as u64 != meta.len() {
        // It changed since `meta` was read, so the headers do not fit it.
        return Err(std::io::ErrorKind::Interrupted.into());
    }
    let mut files = files();
    files.learn(path, stamp, &fingerprint(&bytes));
    files.keep_plain(path, stamp, &bytes);
    Ok(Body::from(bytes))
}

/// The `Range` and `If-Range` headers of the current `GET` request, for an
/// answer that is made without the request.
pub fn range_asked() -> http::HeaderMap {
    crate::extract::request_local("chy.range", http::HeaderMap::new).unwrap_or_default()
}

pub(crate) fn remember_range(method: &Method, headers: &http::HeaderMap) {
    if *method != Method::GET || !headers.contains_key(header::RANGE) {
        return;
    }
    crate::extract::request_local("chy.range", || {
        [header::RANGE, header::IF_RANGE].into_iter().filter_map(|name| Some((name.clone(), headers.get(name)?.clone()))).collect::<http::HeaderMap>()
    });
}

/// Send only the part of the file the browser asks for (`Range: bytes=0-499`),
/// which is how videos seek and downloads resume. `res` is the answer with the
/// whole file at `path`; without a range, or with several, it stays that way.
pub async fn with_range(mut res: Response, path: &Path, headers: &http::HeaderMap) -> Response {
    if res.status() != StatusCode::OK || res.headers().contains_key(header::CONTENT_ENCODING) {
        return res;
    }
    res.headers_mut().insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    let Some(range) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) else { return res };
    // The file changed since the browser got its first part: send all of it.
    if headers.get(header::IF_RANGE).is_some_and(|since| Some(since) != res.headers().get(header::LAST_MODIFIED)) {
        return res;
    }
    let Ok(mut file) = tokio::fs::File::open(path).await else { return res };
    let Ok(size) = file.metadata().await.map(|m| m.len()) else { return res };
    match parse_range(range, size) {
        None => res,
        Some(Err(())) => {
            *res.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
            *res.body_mut() = Body::empty();
            res.headers_mut().insert(header::CONTENT_LENGTH, HeaderValue::from(0));
            if let Ok(v) = HeaderValue::from_str(&format!("bytes */{size}")) {
                res.headers_mut().insert(header::CONTENT_RANGE, v);
            }
            res
        }
        Some(Ok((first, last))) => {
            use tokio::io::AsyncSeekExt;
            if file.seek(std::io::SeekFrom::Start(first)).await.is_err() {
                return res;
            }
            *res.status_mut() = StatusCode::PARTIAL_CONTENT;
            *res.body_mut() = file_body(file.take(last - first + 1));
            res.headers_mut().insert(header::CONTENT_LENGTH, HeaderValue::from(last - first + 1));
            if let Ok(v) = HeaderValue::from_str(&format!("bytes {first}-{last}/{size}")) {
                res.headers_mut().insert(header::CONTENT_RANGE, v);
            }
            res
        }
    }
}

/// The first and last byte asked for. `None`: not one plain range, so it is
/// ignored. `Err`: nothing of it is in the file.
#[allow(clippy::result_unit_err)]
pub fn parse_range(range: &str, size: u64) -> Option<Result<(u64, u64), ()>> {
    let (first, last) = range.trim().strip_prefix("bytes=")?.trim().split_once('-')?;
    let end = size.saturating_sub(1);
    if first.is_empty() {
        let n: u64 = last.parse().ok()?;
        return Some(if n == 0 || size == 0 { Err(()) } else { Ok((size.saturating_sub(n), end)) });
    }
    let first: u64 = first.parse().ok()?;
    let last: u64 = if last.is_empty() { u64::MAX } else { last.parse().ok()? };
    if last < first {
        return None;
    }
    Some(if first >= size { Err(()) } else { Ok((first, last.min(end))) })
}

// ---- versions and compressed copies ---------------------------------------------

/// Larger files are streamed as they are, unless `chy build` compressed them.
const MAX_COMPRESS: u64 = 8 * 1024 * 1024;
/// Larger files get no version in links.
const MAX_VERSION: u64 = 16 * 1024 * 1024;
/// Files up to this size are kept in memory.
const MAX_SMALL: u64 = 64 * 1024;
/// The most bytes of files kept in memory, compressed or not.
const MAX_KEPT: usize = 32 * 1024 * 1024;
/// How long links keep the version of a file before looking at it again. In
/// development a change shows at once.
const RECHECK: Duration = Duration::from_secs(if cfg!(debug_assertions) { 0 } else { 1 });
/// The most files remembered.
const MAX_FILES: usize = 10_000;

type Stamp = (u64, Option<SystemTime>);

/// What is known about a file until it changes.
struct Known {
    stamp: Stamp,
    checked: Instant,
    version: String,
    /// The file itself, when it is small.
    plain: Option<Bytes>,
    /// `None` when compressing it did not help.
    compressed: HashMap<Encoding, Option<Bytes>>,
}

#[derive(Default)]
struct Files {
    known: HashMap<PathBuf, Known>,
    kept: usize,
}

fn files() -> MutexGuard<'static, Files> {
    static FILES: OnceLock<Mutex<Files>> = OnceLock::new();
    FILES.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner())
}

fn stamp(meta: &std::fs::Metadata) -> Stamp {
    (meta.len(), meta.modified().ok())
}

impl Files {
    fn get(&self, path: &Path, stamp: Stamp) -> Option<&Known> {
        self.known.get(path).filter(|k| k.stamp == stamp)
    }

    fn forget(&mut self, path: &Path) {
        if let Some(old) = self.known.remove(path) {
            self.kept -= old.compressed.values().flatten().chain(&old.plain).map(Bytes::len).sum::<usize>();
        }
    }

    fn learn(&mut self, path: &Path, stamp: Stamp, version: &str) {
        if self.get(path, stamp).is_some() {
            return;
        }
        self.forget(path);
        if self.known.len() >= MAX_FILES {
            *self = Self::default();
        }
        self.known.insert(path.to_path_buf(), Known { stamp, checked: Instant::now(), version: version.to_string(), plain: None, compressed: HashMap::new() });
    }

    fn keep_plain(&mut self, path: &Path, stamp: Stamp, bytes: &Bytes) {
        if self.kept + bytes.len() > MAX_KEPT {
            return;
        }
        let Some(known) = self.known.get_mut(path).filter(|k| k.stamp == stamp && k.plain.is_none()) else { return };
        known.plain = Some(bytes.clone());
        self.kept += bytes.len();
    }

    fn keep(&mut self, path: &Path, stamp: Stamp, encoding: Encoding, bytes: Option<Bytes>) {
        let size = bytes.as_ref().map_or(0, Bytes::len);
        if self.kept + size > MAX_KEPT {
            return;
        }
        let Some(known) = self.known.get_mut(path).filter(|k| k.stamp == stamp) else { return };
        if let std::collections::hash_map::Entry::Vacant(slot) = known.compressed.entry(encoding) {
            slot.insert(bytes);
            self.kept += size;
        }
    }
}

/// The fingerprint of a file for a link, at most [`RECHECK`] old.
pub(crate) fn version_of(path: &Path) -> Option<String> {
    if let Some(known) = files().known.get(path).filter(|k| k.checked.elapsed() < RECHECK) {
        return Some(known.version.clone());
    }
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    version_at(path, stamp(&meta))
}

/// The fingerprint of a file that has this `stamp` now, read again only after it changed.
fn version_at(path: &Path, stamp: Stamp) -> Option<String> {
    if stamp.0 > MAX_VERSION {
        return None;
    }
    if let Some(known) = files().known.get_mut(path).filter(|k| k.stamp == stamp) {
        known.checked = Instant::now();
        return Some(known.version.clone());
    }
    let version = fingerprint(&std::fs::read(path).ok()?);
    files().learn(path, stamp, &version);
    Some(version)
}

/// The compressed file: from memory, from `chy build`, or made now.
async fn compressed(path: &Path, meta: &std::fs::Metadata, encoding: Encoding) -> Option<Bytes> {
    let stamp = stamp(meta);
    if let Some(done) = files().get(path, stamp).and_then(|k| k.compressed.get(&encoding)) {
        return done.clone();
    }
    if meta.len() > MAX_VERSION {
        return None;
    }
    let plain = Bytes::from(tokio::fs::read(path).await.ok()?);
    let version = fingerprint(&plain);
    let built = Path::new(optimize::COMPRESSED_DIR).join(format!("{version}.{}", encoding.name()));
    let small = match tokio::fs::read(built).await {
        Ok(bytes) => bytes,
        Err(_) if plain.len() as u64 > MAX_COMPRESS => return None,
        Err(_) => encoding.compress_async(plain.clone(), Effort::Good).await.ok()?,
    };
    let small = (small.len() < plain.len()).then(|| Bytes::from(small));
    let mut files = files();
    files.learn(path, stamp, &version);
    files.keep(path, stamp, encoding, small.clone());
    small
}

/// Delete the smaller versions that `image()` made of a picture, because the
/// picture at `path` was deleted or replaced.
pub fn forget_resized(path: &Path) {
    #[cfg(feature = "images")]
    crate::images::forget(path);
    #[cfg(not(feature = "images"))]
    let _ = path;
}

/// Whether there can be anything for [`forget_resized`] to delete.
pub fn has_resized() -> bool {
    #[cfg(feature = "images")]
    return crate::images::any_made();
    #[cfg(not(feature = "images"))]
    false
}

/// Finds a file of a mount on this machine, from the path after the prefix.
pub(crate) type FileFinder = Arc<dyn Fn(&str) -> Option<PathBuf> + Send + Sync>;

/// The file that the app's `static_files`, or a mount with files anyone may
/// see, serve at `url`.
pub(crate) fn file_at(app: &AppContext, url: &str) -> Option<PathBuf> {
    if is_hidden(url) {
        return None;
    }
    let inside = |prefix: &str| url.strip_prefix(prefix.trim_end_matches('/'))?.strip_prefix('/');
    let file = app
        .static_dirs
        .iter()
        .filter_map(|(prefix, dir)| Some((prefix.len(), dir, inside(prefix)?)))
        .max_by_key(|(length, ..)| *length)
        .map(|(_, dir, rest)| safe_join(dir, rest));
    match file {
        Some(file) => file,
        None => app.mounted_files.iter().find_map(|(prefix, find)| find(inside(prefix)?)),
    }
}

/// Add `?v=<fingerprint>` to the links to stylesheets, scripts and images.
/// Fonts are left alone: stylesheets load them without a version, and the
/// browser would download them twice.
pub(crate) fn version_links(html: String) -> String {
    static LINK: OnceLock<regex::Regex> = OnceLock::new();
    let Some(app) = current_app().filter(|a| !a.static_dirs.is_empty() || !a.mounted_files.is_empty()) else { return html };
    let link = LINK.get_or_init(|| {
        regex::Regex::new(r#"(?i)<(?:link|script|img)\b[^<>]*?\s(?:href|src)=["'](/[^"'?#<>\s]+\.(?:css|js|png|jpe?g|webp|avif|gif|svg|ico))["']"#).expect("valid pattern")
    });
    let mut out = String::with_capacity(html.len() + 64);
    let mut done = 0;
    for found in link.captures_iter(&html) {
        let Some(url) = found.get(1) else { continue };
        let name = percent_encoding::percent_decode_str(url.as_str()).decode_utf8_lossy();
        if let Some(version) = file_at(&app, &name).and_then(|path| version_of(&path)) {
            out.push_str(&html[done..url.end()]);
            out.push_str("?v=");
            out.push_str(&version);
            done = url.end();
        }
    }
    out.push_str(&html[done..]);
    out
}

fn file_body(file: impl tokio::io::AsyncRead + Send + Unpin + 'static) -> Body {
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
    fn ranges() {
        assert_eq!(parse_range("bytes=0-4", 10), Some(Ok((0, 4))));
        assert_eq!(parse_range("bytes=5-", 10), Some(Ok((5, 9))));
        assert_eq!(parse_range("bytes=-3", 10), Some(Ok((7, 9))));
        assert_eq!(parse_range("bytes=-99", 10), Some(Ok((0, 9))));
        assert_eq!(parse_range("bytes=8-99", 10), Some(Ok((8, 9))));
        assert_eq!(parse_range("bytes=10-", 10), Some(Err(())));
        assert_eq!(parse_range("bytes=-1", 0), Some(Err(())));
        for ignored in ["bytes=4-2", "bytes=0-1,3-4", "items=0-1", "bytes=a-b", "bytes=-"] {
            assert_eq!(parse_range(ignored, 10), None, "{ignored}");
        }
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
    async fn a_replaced_file_is_served_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.css");
        let h = http::HeaderMap::new();
        for text in ["one", "three", "one", ""] {
            std::fs::write(&path, text).unwrap();
            for _ in 0..2 {
                let (res, file) = serve(dir.path(), "app.css", &h).await;
                assert_eq!(res.headers()[header::CONTENT_LENGTH], text.len().to_string());
                assert_eq!(res.into_body().to_text().await.unwrap(), text);
                let (path, stamp) = file.unwrap();
                assert_eq!(version_at(&path, stamp).unwrap(), fingerprint(text.as_bytes()));
            }
        }
    }

    #[test]
    fn forgetting_a_file_frees_its_room() {
        let (path, stamp, bytes) = (Path::new("a"), (4, None), Bytes::from_static(b"body"));
        let mut files = Files::default();
        files.learn(path, stamp, "v");
        files.keep_plain(path, stamp, &bytes);
        files.keep_plain(path, stamp, &bytes);
        files.keep(path, stamp, Encoding::Gzip, Some(bytes.slice(..2)));
        assert_eq!(files.kept, 6);
        files.keep_plain(path, (5, None), &bytes);
        files.forget(path);
        assert_eq!(files.kept, 0);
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
