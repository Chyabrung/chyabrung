use crate::client::events::Events;
use crate::client::Error;
use bytes::Bytes;
use futures_util::stream::{BoxStream, Stream, TryStreamExt};
use http::{HeaderMap, StatusCode};
use reqwest::Url;
use serde::de::DeserializeOwned;
use std::borrow::Cow;
use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

/// Everything of an answer but its body.
#[derive(Clone)]
pub(crate) struct Head {
    pub(crate) status: StatusCode,
    pub(crate) headers: HeaderMap,
    pub(crate) url: Url,
    /// The URL as it may appear in logs.
    pub(crate) shown_url: String,
}

/// An answer, with its whole body.
#[derive(Clone)]
pub struct Response(Arc<(Head, Bytes)>);

macro_rules! head_methods {
    () => {
        /// The status: `response.status() == 404`.
        pub fn status(&self) -> StatusCode {
            self.head_ref().status
        }
        /// Whether the status is 2xx.
        pub fn successful(&self) -> bool {
            self.status().is_success()
        }
        /// Whether the status is 3xx.
        pub fn redirect(&self) -> bool {
            self.status().is_redirection()
        }
        /// Whether the status is 4xx or 5xx.
        pub fn failed(&self) -> bool {
            self.client_error() || self.server_error()
        }
        /// Whether the status is 4xx.
        pub fn client_error(&self) -> bool {
            self.status().is_client_error()
        }
        /// Whether the status is 5xx.
        pub fn server_error(&self) -> bool {
            self.status().is_server_error()
        }
        /// A header.
        pub fn header(&self, name: &str) -> Option<&str> {
            self.headers().get(name)?.to_str().ok()
        }
        /// All headers.
        pub fn headers(&self) -> &HeaderMap {
            &self.head_ref().headers
        }
        /// The URL that answered, after redirects.
        pub fn url(&self) -> &Url {
            &self.head_ref().url
        }
    };
}

impl Response {
    pub(crate) fn new(head: Head, body: Bytes) -> Self {
        Self(Arc::new((head, body)))
    }

    pub(crate) fn head_ref(&self) -> &Head {
        &self.0 .0
    }

    head_methods!();

    /// The body.
    pub fn bytes(&self) -> &Bytes {
        &self.0 .1
    }

    /// The body as text.
    pub fn text(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(self.bytes())
    }

    /// The body's JSON as a struct, or as a `serde_json::Value`:
    /// `let user: User = response.json()?;`
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, Error> {
        serde_json::from_slice(self.bytes()).map_err(|e| {
            let body = match self.excerpt() {
                b if b.is_empty() => "an empty body".to_string(),
                b => b,
            };
            Error::decode(format!("The answer of {} is not the expected JSON ({e}): {body}", self.shown_url()))
        })
    }

    /// Turn an answer that is not a 2xx into an [`Error::Status`].
    pub fn ensure_successful(&self) -> Result<Response, Error> {
        if self.successful() {
            Ok(self.clone())
        } else {
            Err(Error::Status(self.clone()))
        }
    }

    pub(crate) fn shown_url(&self) -> &str {
        &self.head_ref().shown_url
    }

    /// The start of the body, for messages.
    pub(crate) fn excerpt(&self) -> String {
        const MAX: usize = 200;
        // Four bytes are the most one character takes.
        let start = String::from_utf8_lossy(&self.bytes()[..self.bytes().len().min(MAX * 4)]).trim().to_string();
        match start.char_indices().nth(MAX) {
            Some((end, _)) => format!("{}...", &start[..end]),
            None => start,
        }
    }
}

impl fmt::Debug for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("Response");
        d.field("status", &self.status()).field("url", &self.shown_url()).field("headers", self.headers());
        d.field("body", &self.excerpt()).finish()
    }
}

/// An answer whose body is still arriving, from
/// [`stream`](crate::client::PendingRequest::stream).
///
/// Read it once: as [`chunks`](Self::chunks), as server-sent
/// [`events`](Self::events), or whole with [`into_response`](Self::into_response).
pub struct StreamedResponse {
    pub(crate) head: Head,
    pub(crate) chunks: Chunks,
}

impl StreamedResponse {
    pub(crate) fn head_ref(&self) -> &Head {
        &self.head
    }

    head_methods!();

    /// The body in pieces, as they arrive:
    ///
    /// ```no_run
    /// # use chyabrung_core::client;
    /// use futures_util::TryStreamExt;
    ///
    /// # async fn run(url: &str) -> chyabrung_core::Result<()> {
    /// let mut chunks = client::get(url).ensure_successful().stream().await?.chunks();
    /// while let Some(chunk) = chunks.try_next().await? {
    ///     println!("{} bytes", chunk.len());
    /// }
    /// # Ok(()) }
    /// ```
    pub fn chunks(self) -> Chunks {
        self.chunks
    }

    /// The body as server-sent events.
    pub fn events(self) -> Events {
        Events::new(self.chunks)
    }

    /// Wait for the rest of the body.
    pub async fn into_response(self) -> Result<Response, Error> {
        let body = self.chunks.collect_all().await?;
        Ok(Response::new(self.head, body))
    }
}

impl fmt::Debug for StreamedResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("StreamedResponse");
        d.field("status", &self.status()).field("url", &self.head.shown_url).field("headers", self.headers()).finish_non_exhaustive()
    }
}

/// The pieces of a body as they arrive: a stream of `Bytes`.
pub struct Chunks(pub(crate) BoxStream<'static, Result<Bytes, Error>>);

impl Chunks {
    pub(crate) async fn collect_all(self) -> Result<Bytes, Error> {
        let all = self.0.try_fold(Vec::new(), |mut all, chunk| async move {
            all.extend_from_slice(&chunk);
            Ok(all)
        });
        all.await.map(Bytes::from)
    }
}

impl Stream for Chunks {
    type Item = Result<Bytes, Error>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.as_mut().poll_next(cx)
    }
}

impl fmt::Debug for Chunks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Chunks")
    }
}
