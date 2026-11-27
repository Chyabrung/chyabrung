//! Server-Sent Events.
//!
//! ```
//! # use chyabrung_core::prelude::*;
//! # use chyabrung_core::sse::{Sse, Event};
//! async fn ticks() -> impl IntoResponse {
//!     let stream = futures_util::stream::iter((1..=3).map(|i| Event::default().data(i.to_string())));
//!     Sse::new(stream)
//! }
//! ```

use crate::body::Body;
use crate::error::Result;
use crate::response::{IntoResponse, Response};
use bytes::Bytes;
use futures_util::stream::{BoxStream, StreamExt};
use futures_util::Stream;
use http::{header, HeaderValue};
use std::convert::Infallible;
use std::time::Duration;

/// A single server-sent event.
#[derive(Debug, Clone, Default)]
pub struct Event {
    buf: String,
}

impl Event {
    /// Set the data (multi-line data is split into several `data:` lines).
    pub fn data(mut self, data: impl AsRef<str>) -> Self {
        for line in data.as_ref().split('\n') {
            self.buf.push_str("data: ");
            self.buf.push_str(line.trim_end_matches('\r'));
            self.buf.push('\n');
        }
        self
    }
    /// Serialize a value as JSON data.
    pub fn json_data<T: serde::Serialize>(self, value: &T) -> Result<Self> {
        Ok(self.data(serde_json::to_string(value)?))
    }
    /// Set the event type.
    pub fn event(mut self, name: impl AsRef<str>) -> Self {
        self.field("event", name.as_ref());
        self
    }
    /// Set the event id.
    pub fn id(mut self, id: impl AsRef<str>) -> Self {
        self.field("id", id.as_ref());
        self
    }
    /// Set the client reconnection delay.
    pub fn retry(mut self, d: Duration) -> Self {
        self.field("retry", &d.as_millis().to_string());
        self
    }
    /// A comment line (ignored by clients; useful as keep-alive).
    pub fn comment(mut self, text: impl AsRef<str>) -> Self {
        self.buf.push_str(": ");
        self.buf.push_str(&text.as_ref().replace('\n', " "));
        self.buf.push('\n');
        self
    }
    fn field(&mut self, name: &str, value: &str) {
        self.buf.push_str(name);
        self.buf.push_str(": ");
        self.buf.push_str(&value.replace(['\n', '\r'], ""));
        self.buf.push('\n');
    }
    /// The wire format of this event.
    pub fn to_bytes(&self) -> Bytes {
        let mut s = self.buf.clone();
        s.push('\n');
        Bytes::from(s)
    }
}

/// An SSE response built from a stream of [`Event`]s.
pub struct Sse {
    stream: BoxStream<'static, Event>,
    keep_alive: Option<Duration>,
}

impl std::fmt::Debug for Sse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sse").field("keep_alive", &self.keep_alive).finish_non_exhaustive()
    }
}

impl Sse {
    /// Create an SSE response from a stream of events.
    pub fn new<S>(stream: S) -> Self
    where
        S: Stream<Item = Event> + Send + 'static,
    {
        Self { stream: stream.boxed(), keep_alive: None }
    }

    /// Create from a fallible stream; the stream ends at the first error.
    pub fn try_new<S, E>(stream: S) -> Self
    where
        S: Stream<Item = std::result::Result<Event, E>> + Send + 'static,
        E: std::fmt::Display + Send + 'static,
    {
        let s = stream
            .take_while(|r| {
                if let Err(e) = r {
                    tracing::warn!("SSE stream error: {e}");
                }
                std::future::ready(r.is_ok())
            })
            .filter_map(|r| std::future::ready(r.ok()));
        Self::new(s)
    }

    /// Send a comment every `interval` to keep proxies from closing the connection.
    pub fn keep_alive(mut self, interval: Duration) -> Self {
        self.keep_alive = Some(interval);
        self
    }
}

impl IntoResponse for Sse {
    fn into_response(self) -> Response {
        let body = match self.keep_alive {
            None => Body::from_stream(self.stream.map(|e| Ok::<_, Infallible>(e.to_bytes()))),
            Some(every) => {
                let state = (self.stream, tokio::time::interval_at(tokio::time::Instant::now() + every, every));
                let s = futures_util::stream::unfold(state, |(mut stream, mut tick)| async move {
                    tokio::select! {
                        ev = stream.next() => ev.map(|e| (Ok::<_, Infallible>(e.to_bytes()), (stream, tick))),
                        _ = tick.tick() => Some((Ok(Bytes::from_static(b": keep-alive\n\n")), (stream, tick))),
                    }
                });
                Body::from_stream(s)
            }
        };
        let mut res = Response::new(body);
        let h = res.headers_mut();
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        h.insert("x-accel-buffering", HeaderValue::from_static("no"));
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_format() {
        let e = Event::default().event("msg").id("1").data("a\nb");
        assert_eq!(&e.to_bytes()[..], b"event: msg\nid: 1\ndata: a\ndata: b\n\n");
    }

    #[tokio::test]
    async fn stream_body() {
        let s = futures_util::stream::iter(vec![Event::default().data("x")]);
        let res = Sse::new(s).into_response();
        assert_eq!(res.headers()[header::CONTENT_TYPE], "text/event-stream");
        let body = res.into_body().to_text().await.unwrap();
        assert_eq!(body, "data: x\n\n");
    }
}
