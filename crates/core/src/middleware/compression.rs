use super::{Middleware, Next};
use crate::body::Body;
use crate::request::Request;
use crate::response::Response;
use flate2::write::{DeflateEncoder, GzEncoder};
use futures_util::future::BoxFuture;
use http::{header, HeaderValue};
use http_body::Body as _;
use std::io::Write;

/// Response compression (gzip / deflate) for buffered, compressible responses.
///
/// Streaming responses (e.g. SSE) and already-encoded responses are passed through.
#[derive(Debug, Clone)]
pub struct Compression {
    min_size: usize,
    level: u32,
}

/// Create the [`Compression`] middleware with defaults (min 860 bytes, level 6).
pub fn compression() -> Compression {
    Compression { min_size: 860, level: 6 }
}

impl Compression {
    /// Minimum body size to compress.
    pub fn min_size(mut self, n: usize) -> Self {
        self.min_size = n;
        self
    }
    /// Compression level 0-9.
    pub fn level(mut self, level: u32) -> Self {
        self.level = level.min(9);
        self
    }
}

#[derive(Clone, Copy)]
enum Enc {
    Gzip,
    Deflate,
}

fn negotiate(accept: &str) -> Option<Enc> {
    let mut best = None;
    for part in accept.split(',') {
        let mut it = part.trim().split(';');
        let name = it.next().unwrap_or("").trim().to_ascii_lowercase();
        let q_zero = it.any(|p| matches!(p.trim(), "q=0" | "q=0.0" | "q=0.00" | "q=0.000"));
        if q_zero {
            continue;
        }
        match name.as_str() {
            "gzip" | "x-gzip" => return Some(Enc::Gzip),
            "deflate" => best = Some(Enc::Deflate),
            "*" => best = best.or(Some(Enc::Gzip)),
            _ => {}
        }
    }
    best
}

fn compressible(ct: &str) -> bool {
    let ct = ct.to_ascii_lowercase();
    ct.starts_with("text/")
        && !ct.starts_with("text/event-stream")
        || ct.contains("json")
        || ct.contains("javascript")
        || ct.contains("xml")
        || ct.contains("svg")
        || ct.contains("wasm")
}

impl Middleware for Compression {
    fn handle(&self, req: Request, next: Next) -> BoxFuture<'static, Response> {
        let cfg = self.clone();
        let enc = req
            .headers()
            .get(header::ACCEPT_ENCODING)
            .and_then(|v| v.to_str().ok())
            .and_then(negotiate);
        Box::pin(async move {
            let res = next(req).await;
            let Some(enc) = enc else { return res };
            let ct_ok = res
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(compressible)
                .unwrap_or(false);
            let exact = res.body().size_hint().exact();
            if !ct_ok
                || res.headers().contains_key(header::CONTENT_ENCODING)
                || exact.map(|n| (n as usize) < cfg.min_size).unwrap_or(true)
            {
                return res;
            }
            let (mut parts, body) = res.into_parts();
            let bytes = match body.to_bytes().await {
                Ok(b) => b,
                Err(e) => {
                    tracing::warn!("compression: failed to read body: {e}");
                    return Response::from_parts(parts, Body::empty());
                }
            };
            let level = flate2::Compression::new(cfg.level);
            let out = match enc {
                Enc::Gzip => {
                    let mut e = GzEncoder::new(Vec::with_capacity(bytes.len() / 2), level);
                    e.write_all(&bytes).and_then(|_| e.finish())
                }
                Enc::Deflate => {
                    let mut e = DeflateEncoder::new(Vec::with_capacity(bytes.len() / 2), level);
                    e.write_all(&bytes).and_then(|_| e.finish())
                }
            };
            match out {
                Ok(data) => {
                    parts.headers.insert(
                        header::CONTENT_ENCODING,
                        HeaderValue::from_static(match enc {
                            Enc::Gzip => "gzip",
                            Enc::Deflate => "deflate",
                        }),
                    );
                    parts.headers.remove(header::CONTENT_LENGTH);
                    parts.headers.append(header::VARY, HeaderValue::from_static("Accept-Encoding"));
                    Response::from_parts(parts, Body::from(data))
                }
                Err(_) => Response::from_parts(parts, Body::from(bytes)),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiation() {
        assert!(matches!(negotiate("gzip, deflate, br"), Some(Enc::Gzip)));
        assert!(matches!(negotiate("deflate"), Some(Enc::Deflate)));
        assert!(negotiate("gzip;q=0").is_none());
        assert!(negotiate("br").is_none());
    }

    #[test]
    fn content_types() {
        assert!(compressible("text/html; charset=utf-8"));
        assert!(compressible("application/json"));
        assert!(!compressible("image/png"));
        assert!(!compressible("text/event-stream"));
    }
}
