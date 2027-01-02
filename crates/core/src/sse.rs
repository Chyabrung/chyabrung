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
use crate::error::{Error, Result};
use crate::response::{IntoResponse, Response};
use bytes::Bytes;
use futures_util::stream::{BoxStream, StreamExt};
use futures_util::Stream;
use http::{header, HeaderValue};
use std::convert::Infallible;
use std::future::Future;
use std::time::Duration;

/// A single server-sent event.
#[derive(Debug, Clone, Default)]
pub struct Event {
    buf: String,
}

impl Event {
    /// Set the data (multi-line data is split into several `data:` lines).
    pub fn data(mut self, data: impl AsRef<str>) -> Self {
        // A lone `\r` ends a line too: left in, text could start its own fields.
        for line in data.as_ref().replace("\r\n", "\n").split(['\n', '\r']) {
            self.buf.push_str("data: ");
            self.buf.push_str(line);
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
        self.buf.push_str(&text.as_ref().replace(['\n', '\r'], " "));
        self.buf.push('\n');
        self
    }
    fn field(&mut self, name: &str, value: &str) {
        self.buf.push_str(name);
        self.buf.push_str(": ");
        self.buf.push_str(&value.replace(['\n', '\r'], ""));
        self.buf.push('\n');
    }
    pub(crate) fn as_str(&self) -> &str {
        &self.buf
    }
    pub(crate) fn from_wire(buf: String) -> Self {
        Self { buf }
    }
    /// The wire format of this event.
    pub fn to_bytes(&self) -> Bytes {
        let mut s = self.buf.clone();
        s.push('\n');
        Bytes::from(s)
    }
}

impl From<&str> for Event {
    fn from(data: &str) -> Self {
        Event::default().data(data)
    }
}

impl From<String> for Event {
    fn from(data: String) -> Self {
        Event::default().data(data)
    }
}

/// Sends events to the visitor of an [`Sse::channel`].
#[derive(Debug, Clone)]
pub struct SseSender {
    tx: tokio::sync::mpsc::Sender<Event>,
}

impl SseSender {
    /// Send an [`Event`], or text as its data. Waits while the visitor's
    /// connection is slower than you send.
    pub async fn send(&self, event: impl Into<Event>) -> Result<()> {
        self.tx.send(event.into()).await.map_err(|_| Error::internal("The event stream is closed"))
    }

    /// Send the HTML of a view: the new content of a `data-live` element.
    pub async fn send_view(&self, view: crate::view::View) -> Result<()> {
        self.send(view.render()?).await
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
    /// Create an SSE response from a stream of events. The stream keeps the
    /// context of the request: its app, database and tenant.
    pub fn new<S>(stream: S) -> Self
    where
        S: Stream<Item = Event> + Send + 'static,
    {
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        Self::written(rx, async move {
            let mut stream = std::pin::pin!(stream);
            while let Some(event) = stream.next().await {
                if tx.send(event).await.is_err() {
                    break;
                }
            }
            Ok(())
        })
    }

    /// A stream that needs nothing of the request.
    pub(crate) fn plain(stream: impl Stream<Item = Event> + Send + 'static) -> Self {
        Self { stream: stream.boxed(), keep_alive: None }
    }

    /// What arrives at `rx` while `write` runs in the context of the request.
    fn written(rx: tokio::sync::mpsc::Receiver<Event>, write: impl Future<Output = Result<()>> + Send + 'static) -> Self {
        let events = futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|e| (e, rx)) });
        let writer = crate::task::Context::capture().scope(write);
        let writer = futures_util::stream::once(writer).filter_map(|done| {
            if let Err(e) = done {
                tracing::error!("SSE stream stopped: {}", e.message());
            }
            std::future::ready(None)
        });
        Self::plain(futures_util::stream::select(events, writer))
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

    /// Write events from an async closure, as they come:
    ///
    /// ```
    /// # use chyabrung_core::prelude::*;
    /// async fn countdown() -> Sse {
    ///     Sse::channel(|sender| async move {
    ///         for n in (1..=3).rev() {
    ///             sender.send(n.to_string()).await?;
    ///             tokio::time::sleep(1.seconds()).await;
    ///         }
    ///         Ok(())
    ///     })
    /// }
    /// ```
    ///
    /// The response ends when the closure returns; an error is logged. When
    /// the visitor leaves, the closure is stopped.
    pub fn channel<F, Fut>(write: F) -> Self
    where
        F: FnOnce(SseSender) -> Fut,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        let (tx, rx) = tokio::sync::mpsc::channel(16);
        Self::written(rx, write(SseSender { tx }))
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

    #[test]
    fn line_breaks_cannot_start_a_new_field() {
        let e = Event::default().data("a\revent: fake\r\nb");
        assert_eq!(&e.to_bytes()[..], b"data: a\ndata: event: fake\ndata: b\n\n");
    }

    #[tokio::test]
    async fn stream_body() {
        let s = futures_util::stream::iter(vec![Event::default().data("x")]);
        let res = Sse::new(s).into_response();
        assert_eq!(res.headers()[header::CONTENT_TYPE], "text/event-stream");
        let body = res.into_body().to_text().await.unwrap();
        assert_eq!(body, "data: x\n\n");
    }

    #[tokio::test]
    async fn channel_sends_until_the_closure_ends() {
        let sse = Sse::channel(|sender| async move {
            for n in 0..40 {
                sender.send(n.to_string()).await?;
            }
            sender.send(Event::default().event("end").data("bye")).await?;
            Err(Error::internal("stops the stream"))
        });
        let body = sse.into_response().into_body().to_text().await.unwrap();
        assert!(body.starts_with("data: 0\n\ndata: 1\n\n"), "{body}");
        assert!(body.ends_with("data: 39\n\nevent: end\ndata: bye\n\n"), "{body}");
    }
}
