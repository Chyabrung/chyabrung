//! What every app gets without asking: compressed responses and `304 Not
//! Modified` for pages the browser already has.
//!
//! Text, JSON, JavaScript, SVG and WebAssembly responses are compressed with
//! Brotli or gzip, whichever the browser accepts. Successful `GET` responses
//! get an `ETag`, so a browser that asks again for an unchanged page receives
//! an empty `304` instead of the page.
//!
//! One response opts out with its `Cache-Control` header: `no-transform`
//! turns compression off and `no-store` turns the `ETag` off. For the whole
//! app use [`App::without_compression`](crate::App::without_compression) and
//! [`App::without_etags`](crate::App::without_etags).
//!
//! Streams (server-sent events, large files) are passed on untouched.

use crate::body::Body;
use crate::response::Response;
use bytes::Bytes;
use http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use http_body::Body as _;
use std::hash::Hasher;
use std::io::Write;

/// Where `chy build` puts compressed copies of the files in `public/` and
/// `dist/rust/`, named after the [`fingerprint`] of the original.
pub const COMPRESSED_DIR: &str = "dist/compressed";
/// Smaller bodies gain nothing from compression: they fit in one packet.
pub const MIN_SIZE: usize = 860;
/// Larger bodies get no `ETag`.
const MAX_ETAG_SIZE: u64 = 8 * 1024 * 1024;
/// Larger bodies are compressed away from the threads that answer requests.
const BLOCKING_SIZE: usize = 64 * 1024;

/// How a body is compressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Encoding {
    /// `br`
    Brotli,
    /// `gzip`
    Gzip,
}

/// How hard to try: quickly for pages, thoroughly for files compressed once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effort {
    /// For a response made just now.
    Fast,
    /// For a file kept in memory after it is compressed.
    Good,
    /// For `chy build`.
    Best,
}

impl Encoding {
    /// The `Content-Encoding` name, also used as a file extension.
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Brotli => "br",
            Encoding::Gzip => "gzip",
        }
    }

    /// The encoding a client prefers, from its `Accept-Encoding` header.
    pub fn accepted(headers: &HeaderMap) -> Option<Encoding> {
        negotiate(headers.get(header::ACCEPT_ENCODING)?.to_str().ok()?)
    }

    /// Compress `data`.
    pub fn compress(self, data: &[u8], effort: Effort) -> std::io::Result<Vec<u8>> {
        match self {
            Encoding::Gzip => {
                let level = if effort == Effort::Fast { 6 } else { 9 };
                let mut gz = flate2::write::GzEncoder::new(Vec::with_capacity(data.len() / 3), flate2::Compression::new(level));
                gz.write_all(data)?;
                gz.finish()
            }
            Encoding::Brotli => {
                let quality = match effort {
                    Effort::Fast => 4,
                    Effort::Good => 9,
                    Effort::Best => 11,
                };
                let mut out = Vec::with_capacity(data.len() / 3);
                {
                    let mut br = brotli::CompressorWriter::new(&mut out, 4096, quality, 22);
                    br.write_all(data)?;
                    br.flush()?;
                }
                Ok(out)
            }
        }
    }

    /// [`compress`](Self::compress), without holding up other requests when `data` is large.
    pub(crate) async fn compress_async(self, data: Bytes, effort: Effort) -> std::io::Result<Vec<u8>> {
        if data.len() < BLOCKING_SIZE {
            return self.compress(&data, effort);
        }
        tokio::task::spawn_blocking(move || self.compress(&data, effort)).await.map_err(std::io::Error::other)?
    }
}

fn negotiate(accept: &str) -> Option<Encoding> {
    let mut best: Option<(f32, Encoding)> = None;
    // `*` stands for what is not named: `gzip;q=0, *` still refuses gzip.
    let mut any = None;
    let mut gzip_named = false;
    for part in accept.split(',') {
        let mut it = part.split(';');
        let name = it.next().unwrap_or("").trim().to_ascii_lowercase();
        let q = it.find_map(|p| p.trim().strip_prefix("q=")?.trim().parse::<f32>().ok()).unwrap_or(1.0);
        let enc = match name.as_str() {
            "br" => Encoding::Brotli,
            "gzip" | "x-gzip" => {
                gzip_named = true;
                Encoding::Gzip
            }
            "*" => {
                any = Some(q);
                continue;
            }
            _ => continue,
        };
        // On a tie, Brotli wins: it makes smaller files.
        if q > 0.0 && best.is_none_or(|(b, _)| q > b || (q == b && enc == Encoding::Brotli)) {
            best = Some((q, enc));
        }
    }
    if let Some(q) = any.filter(|q| !gzip_named && *q > 0.0 && best.is_none_or(|(b, _)| *q > b)) {
        best = Some((q, Encoding::Gzip));
    }
    best.map(|(_, e)| e)
}

/// Whether compression helps this `Content-Type` (images and video are
/// compressed already).
pub fn compressible(content_type: &str) -> bool {
    let ct = content_type.to_ascii_lowercase();
    (ct.starts_with("text/") && !ct.starts_with("text/event-stream"))
        || ["json", "javascript", "xml", "svg", "wasm", "font/ttf", "font/otf"].iter().any(|t| ct.contains(t))
}

/// A short name for some content: the same bytes always give the same name.
pub fn fingerprint(data: &[u8]) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    h.write(data);
    format!("{:016x}", h.finish())
}

/// Whether the client already has the version `etag` (`If-None-Match`).
pub(crate) fn has_version(headers: &HeaderMap, etag: &str) -> bool {
    let plain = |t: &str| t.trim().trim_start_matches("W/").to_string();
    let etag = plain(etag);
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| v.split(',').any(|t| t.trim() == "*" || plain(t) == etag))
}

/// Tell caches that the response depends on `Accept-Encoding`.
pub(crate) fn vary_on_encoding(headers: &mut HeaderMap) {
    let known = headers
        .get_all(header::VARY)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| v.split(',').any(|h| h.trim() == "*" || h.trim().eq_ignore_ascii_case("accept-encoding")));
    if !known {
        headers.append(header::VARY, HeaderValue::from_static("accept-encoding"));
    }
}

/// What an app turned off.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Settings {
    pub compression: bool,
    pub etags: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { compression: true, etags: true }
    }
}

/// The parts of a request that [`finish`] needs after it was handled.
pub(crate) struct Asked {
    get: bool,
    headers: HeaderMap,
}

impl Asked {
    pub fn of(method: &Method, headers: &HeaderMap) -> Self {
        let mut kept = HeaderMap::new();
        for name in [header::ACCEPT_ENCODING, header::IF_NONE_MATCH] {
            for v in headers.get_all(&name) {
                kept.append(name.clone(), v.clone());
            }
        }
        Self { get: method == Method::GET, headers: kept }
    }
}

fn not_modified(mut parts: http::response::Parts) -> Response {
    parts.status = StatusCode::NOT_MODIFIED;
    parts.headers.remove(header::CONTENT_LENGTH);
    parts.headers.remove(header::CONTENT_ENCODING);
    Response::from_parts(parts, Body::empty())
}

/// Add the `ETag`, answer `304` when the client has this version, compress.
pub(crate) async fn finish(asked: Asked, settings: Settings, res: Response) -> Response {
    let ok = res.status() == StatusCode::OK;
    let headers = res.headers();
    let text = |name: header::HeaderName| headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let cache = text(header::CACHE_CONTROL).to_ascii_lowercase();
    let own_etag = headers.get(header::ETAG).and_then(|v| v.to_str().ok());
    if settings.etags && ok && asked.get && own_etag.is_some_and(|t| has_version(&asked.headers, t)) {
        return not_modified(res.into_parts().0);
    }
    // A stream has no known size and must not be collected.
    let Some(size) = res.body().size_hint().exact().filter(|n| *n > 0) else { return res };
    let tag = settings.etags && ok && asked.get && own_etag.is_none() && size <= MAX_ETAG_SIZE && !cache.contains("no-store");
    let may_compress = settings.compression
        && size >= MIN_SIZE as u64
        && res.status() != StatusCode::PARTIAL_CONTENT
        && !headers.contains_key(header::CONTENT_ENCODING)
        && !headers.contains_key(header::CONTENT_RANGE)
        && !cache.contains("no-transform")
        && compressible(text(header::CONTENT_TYPE));
    let encoding = may_compress.then(|| Encoding::accepted(&asked.headers)).flatten();
    if !tag && encoding.is_none() {
        let mut res = res;
        if may_compress {
            vary_on_encoding(res.headers_mut());
        }
        return res;
    }

    let (mut parts, body) = res.into_parts();
    let bytes = match body.to_bytes().await {
        Ok(b) => b,
        Err(e) => {
            tracing::error!("cannot read the response body: {e}");
            parts.status = StatusCode::INTERNAL_SERVER_ERROR;
            parts.headers.remove(header::CONTENT_LENGTH);
            return Response::from_parts(parts, Body::empty());
        }
    };
    if may_compress {
        vary_on_encoding(&mut parts.headers);
    }
    if tag {
        // Weak (`W/`): the compressed and the plain body share it.
        let etag = format!("W/\"{}\"", fingerprint(&bytes));
        if let Ok(v) = HeaderValue::from_str(&etag) {
            parts.headers.insert(header::ETAG, v);
        }
        // Only the visitor's own browser keeps it, and asks every time.
        parts.headers.entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("private, no-cache"));
        if has_version(&asked.headers, &etag) {
            return not_modified(parts);
        }
    }
    if let Some(encoding) = encoding {
        match encoding.compress_async(bytes.clone(), Effort::Fast).await {
            Ok(small) if small.len() < bytes.len() => {
                parts.headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding.name()));
                parts.headers.remove(header::CONTENT_LENGTH);
                // The bytes changed, so an exact `ETag` no longer holds.
                let etag = parts.headers.get(header::ETAG).and_then(|v| v.to_str().ok()).filter(|t| !t.starts_with("W/"));
                if let Some(weak) = etag.and_then(|t| HeaderValue::from_str(&format!("W/{t}")).ok()) {
                    parts.headers.insert(header::ETAG, weak);
                }
                return Response::from_parts(parts, Body::from(small));
            }
            Ok(_) => {}
            Err(e) => tracing::warn!("cannot compress a response: {e}"),
        }
    }
    Response::from_parts(parts, Body::from(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiation() {
        assert_eq!(negotiate("gzip, deflate, br"), Some(Encoding::Brotli));
        assert_eq!(negotiate("gzip"), Some(Encoding::Gzip));
        assert_eq!(negotiate("br;q=0.5, gzip"), Some(Encoding::Gzip));
        assert_eq!(negotiate("br;q=0, *"), Some(Encoding::Gzip));
        assert_eq!(negotiate("gzip;q=0"), None);
        assert_eq!(negotiate("gzip;q=0, *"), None, "`*` is for what is not named");
        assert_eq!(negotiate("*, gzip;q=0, br;q=0.1"), Some(Encoding::Brotli));
        assert_eq!(negotiate("deflate"), None);
    }

    #[test]
    fn content_types() {
        assert!(compressible("text/html; charset=utf-8"));
        assert!(compressible("application/json"));
        assert!(!compressible("image/png"));
        assert!(!compressible("text/event-stream"));
    }

    #[test]
    fn versions_compare_weakly() {
        let mut h = HeaderMap::new();
        h.insert(header::IF_NONE_MATCH, HeaderValue::from_static("\"a\", W/\"b\""));
        assert!(has_version(&h, "W/\"a\"") && has_version(&h, "\"b\""));
        assert!(!has_version(&h, "\"c\""));
    }
}
