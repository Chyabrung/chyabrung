//! WebSocket support.
//!
//! ```no_run
//! # use chyabrung_core::prelude::*;
//! # use chyabrung_core::ws::{WebSocketUpgrade, Message};
//! async fn echo(ws: WebSocketUpgrade) -> Response {
//!     ws.on_upgrade(|mut socket| async move {
//!         while let Some(Ok(msg)) = socket.recv().await {
//!             if socket.send(msg).await.is_err() { break; }
//!         }
//!     })
//! }
//! ```

use crate::error::{Error, Result};
use crate::extract::FromRequestParts;
use crate::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use http::request::Parts;
use http::{header, HeaderValue, StatusCode};
use hyper::upgrade::OnUpgrade;
use hyper_util::rt::TokioIo;
use std::future::Future;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::WebSocketStream;

pub use tokio_tungstenite::tungstenite::protocol::frame::CloseFrame;
pub use tokio_tungstenite::tungstenite::Message;

/// Extractor for a WebSocket upgrade request.
pub struct WebSocketUpgrade {
    key: String,
    on_upgrade: OnUpgrade,
    protocol: Option<HeaderValue>,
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
        Ok(Self { key, on_upgrade, protocol })
    }
}

impl WebSocketUpgrade {
    /// Complete the upgrade and run `callback` with the socket in a new task.
    pub fn on_upgrade<F, Fut>(self, callback: F) -> Response
    where
        F: FnOnce(WebSocket) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let accept = derive_accept_key(self.key.as_bytes());
        let on_upgrade = self.on_upgrade;
        tokio::spawn(async move {
            match on_upgrade.await {
                Ok(upgraded) => {
                    let stream = WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Server, None).await;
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
