//! WebSockets for Chyabrung apps.
//!
//! ```no_run
//! # use chyabrung_core::prelude::*;
//! # use chyabrung_ws::{WebSocketUpgrade, Message};
//! async fn echo(ws: WebSocketUpgrade) -> Response {
//!     ws.on_upgrade(|mut socket| async move {
//!         while let Some(Ok(msg)) = socket.recv().await {
//!             if socket.send(msg).await.is_err() { break; }
//!         }
//!     })
//! }
//! ```
//!
//! Browsers send cookies with WebSocket connections opened by *any* page,
//! so a connection whose `Origin` names a different host than the request
//! is refused with `403`: another site cannot talk to your socket as the
//! logged-in user. Clients that send no `Origin` (servers, CLI tools) are
//! accepted. Allow other front-end hosts with [`WebSocketUpgrade::allow_origin`].
//!
//! Messages are limited to 2 MiB by default ([`WebSocketUpgrade::max_message_size`]).

#![warn(missing_docs)]
#![forbid(unsafe_code)]

use chyabrung_core::{Error, FromRequestParts, IntoResponse, Response, Result};
use futures_util::{SinkExt, StreamExt};
use http::request::Parts;
use http::{header, HeaderValue, StatusCode};
use hyper::upgrade::OnUpgrade;
use hyper_util::rt::TokioIo;
use std::future::Future;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::WebSocketStream;

pub use tokio_tungstenite::tungstenite::protocol::frame::CloseFrame;
pub use tokio_tungstenite::tungstenite::Message;

/// Default largest message (and frame) a client may send: 2 MiB, like request bodies.
pub const DEFAULT_MAX_MESSAGE_SIZE: usize = chyabrung_core::request::DEFAULT_BODY_LIMIT;

/// Extractor for a WebSocket upgrade request.
pub struct WebSocketUpgrade {
    key: String,
    on_upgrade: OnUpgrade,
    protocol: Option<HeaderValue>,
    /// The `Origin` header, if the client sent one.
    origin: Option<String>,
    /// The host the request was sent to (`Host` header, without the port).
    host: Option<String>,
    allowed_origins: Vec<String>,
    any_origin: bool,
    max_message_size: usize,
}

/// The host name of an origin or host header value, lower-cased and
/// without scheme or port (`https://App.example:8443` → `app.example`).
fn host_name(s: &str) -> Option<String> {
    let rest = s.split_once("://").map_or(s, |(_, r)| r);
    let authority = rest.split('/').next().unwrap_or("");
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => authority.split(':').next().unwrap_or(""),
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

impl std::fmt::Debug for WebSocketUpgrade {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebSocketUpgrade").finish_non_exhaustive()
    }
}

fn header_contains(parts: &Parts, name: header::HeaderName, needle: &str) -> bool {
    parts
        .headers
        .get_all(name)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| v.split(',').any(|t| t.trim().eq_ignore_ascii_case(needle)))
}

impl FromRequestParts for WebSocketUpgrade {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        if parts.method != http::Method::GET {
            return Err(Error::new(StatusCode::METHOD_NOT_ALLOWED, "WebSocket upgrades must use GET"));
        }
        if !header_contains(parts, header::CONNECTION, "upgrade") || !header_contains(parts, header::UPGRADE, "websocket") {
            return Err(Error::bad_request("Expected a WebSocket upgrade request"));
        }
        if parts.headers.get(header::SEC_WEBSOCKET_VERSION).map(|v| v.as_bytes()) != Some(b"13") {
            return Err(Error::bad_request("Unsupported WebSocket version (expected 13)"));
        }
        let key = parts
            .headers
            .get(header::SEC_WEBSOCKET_KEY)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| Error::bad_request("Missing Sec-WebSocket-Key"))?
            .to_string();
        let on_upgrade = parts
            .extensions
            .remove::<OnUpgrade>()
            .ok_or_else(|| Error::internal("Connection is not upgradable (HTTP/1.1 required)"))?;
        let protocol = parts.headers.get(header::SEC_WEBSOCKET_PROTOCOL).and_then(|v| {
            v.to_str().ok().and_then(|s| s.split(',').next()).and_then(|p| HeaderValue::from_str(p.trim()).ok())
        });
        let text = |name: header::HeaderName| parts.headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
        let origin = text(header::ORIGIN);
        let host = text(header::HOST).or_else(|| parts.uri.host().map(str::to_owned)).and_then(|h| host_name(&h));
        Ok(Self {
            key,
            on_upgrade,
            protocol,
            origin,
            host,
            allowed_origins: Vec::new(),
            any_origin: false,
            max_message_size: DEFAULT_MAX_MESSAGE_SIZE,
        })
    }
}

impl WebSocketUpgrade {
    /// Also accept connections from pages on this origin
    /// (e.g. `https://app.example.com` for a separate front end). Pages on
    /// the same host as the request are always accepted.
    pub fn allow_origin(mut self, origin: impl Into<String>) -> Self {
        self.allowed_origins.push(origin.into());
        self
    }

    /// Accept connections from pages on any site. Only safe when the socket
    /// does not rely on cookies to know who is connected.
    pub fn allow_any_origin(mut self) -> Self {
        self.any_origin = true;
        self
    }

    /// The largest message (and frame) a client may send, in bytes (default 2 MiB).
    /// Bigger messages close the connection.
    pub fn max_message_size(mut self, bytes: usize) -> Self {
        self.max_message_size = bytes;
        self
    }

    /// Whether the page that opened the connection may use this socket.
    fn origin_allowed(&self) -> bool {
        let Some(origin) = self.origin.as_deref() else { return true };
        if self.any_origin {
            return true;
        }
        let origin_trim = origin.trim_end_matches('/');
        if self.allowed_origins.iter().any(|o| o.trim_end_matches('/').eq_ignore_ascii_case(origin_trim)) {
            return true;
        }
        match (host_name(origin), &self.host) {
            (Some(o), Some(h)) => o == *h,
            _ => false,
        }
    }

    /// Complete the upgrade and run `callback` with the socket in a new task.
    /// Returns `403` when the connection comes from a page on another site
    /// (see [`allow_origin`](Self::allow_origin)).
    pub fn on_upgrade<F, Fut>(self, callback: F) -> Response
    where
        F: FnOnce(WebSocket) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        if !self.origin_allowed() {
            return Error::forbidden(format!(
                "WebSocket connections from {} are not allowed; use `.allow_origin(..)` to accept them",
                self.origin.as_deref().unwrap_or("this page")
            ))
            .with_code("websocket_origin_not_allowed")
            .into_response();
        }
        let accept = derive_accept_key(self.key.as_bytes());
        let on_upgrade = self.on_upgrade;
        let config = WebSocketConfig {
            max_message_size: Some(self.max_message_size),
            max_frame_size: Some(self.max_message_size),
            ..Default::default()
        };
        chyabrung_core::task::spawn_carried(async move {
            match on_upgrade.await {
                Ok(upgraded) => {
                    let stream = WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Server, Some(config)).await;
                    callback(WebSocket { inner: stream }).await;
                }
                Err(e) => tracing::warn!("websocket upgrade failed: {e}"),
            }
        });
        let mut res = StatusCode::SWITCHING_PROTOCOLS.into_response();
        let h = res.headers_mut();
        h.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
        h.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
        if let Ok(v) = HeaderValue::from_str(&accept) {
            h.insert(header::SEC_WEBSOCKET_ACCEPT, v);
        }
        if let Some(p) = self.protocol {
            h.insert(header::SEC_WEBSOCKET_PROTOCOL, p);
        }
        res
    }
}

/// An established WebSocket connection.
pub struct WebSocket {
    inner: WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>,
}

impl std::fmt::Debug for WebSocket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebSocket").finish_non_exhaustive()
    }
}

impl WebSocket {
    /// Receive the next message (`None` when the connection closed).
    pub async fn recv(&mut self) -> Option<Result<Message>> {
        self.inner.next().await.map(|r| r.map_err(|e| Error::bad_request(format!("WebSocket error: {e}"))))
    }

    /// Send a message.
    pub async fn send(&mut self, msg: Message) -> Result<()> {
        self.inner
            .send(msg)
            .await
            .map_err(|e| Error::internal(format!("WebSocket send failed: {e}")))
    }

    /// Send a text message.
    pub async fn send_text(&mut self, text: impl Into<String>) -> Result<()> {
        self.send(Message::Text(text.into())).await
    }

    /// Send a value as a JSON text message.
    pub async fn send_json<T: serde::Serialize>(&mut self, value: &T) -> Result<()> {
        self.send_text(serde_json::to_string(value)?).await
    }

    /// Close the connection.
    pub async fn close(mut self) -> Result<()> {
        self.inner
            .close(None)
            .await
            .map_err(|e| Error::internal(format!("WebSocket close failed: {e}")))
    }
}
