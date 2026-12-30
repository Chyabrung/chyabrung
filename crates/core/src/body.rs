//! The HTTP body type used throughout Chyabrung.

use bytes::Bytes;
use futures_util::{Stream, TryStreamExt};
use http_body::{Body as HttpBody, Frame, SizeHint};
use http_body_util::{combinators::UnsyncBoxBody, BodyExt, Empty, Full, Limited, StreamBody};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

/// A type-erased, thread-safe error.
pub type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

/// A streaming HTTP body.
///
/// `Body` is used both for requests and responses. It can wrap fully
/// buffered data ([`Bytes`], `String`, `Vec<u8>`) or any stream of bytes.
pub struct Body {
    inner: UnsyncBoxBody<Bytes, BoxError>,
}

impl Body {
    /// Wrap any [`http_body::Body`] implementation.
    pub fn new<B>(body: B) -> Self
    where
        B: HttpBody<Data = Bytes> + Send + 'static,
        B::Error: Into<BoxError>,
    {
        Self { inner: body.map_err(Into::into).boxed_unsync() }
    }

    /// Wrap a body that fails when nothing arrives for `idle`.
    pub(crate) fn with_idle_timeout<B>(body: B, idle: std::time::Duration) -> Self
    where
        B: HttpBody<Data = Bytes> + Send + Unpin + 'static,
        B::Error: Into<BoxError>,
    {
        Self::new(IdleTimeout { body, idle, timer: None })
    }

    /// An empty body.
    pub fn empty() -> Self {
        Self::new(Empty::<Bytes>::new())
    }

    /// Create a body from a stream of byte chunks.
    pub fn from_stream<S, E>(stream: S) -> Self
    where
        S: Stream<Item = Result<Bytes, E>> + Send + 'static,
        E: Into<BoxError> + 'static,
    {
        let stream = stream.map_ok(Frame::data).map_err(Into::into);
        Self::new(StreamBody::new(stream))
    }

    /// The body's bytes as a stream of chunks.
    pub fn into_data_stream(self) -> futures_util::stream::BoxStream<'static, Result<Bytes, BoxError>> {
        use futures_util::StreamExt;
        Box::pin(http_body_util::BodyStream::new(self).filter_map(|frame| async move {
            match frame {
                Ok(f) => f.into_data().ok().map(Ok),
                Err(e) => Some(Err(e)),
            }
        }))
    }

    /// Collect the full body into memory.
    pub async fn to_bytes(self) -> Result<Bytes, BoxError> {
        Ok(self.inner.collect().await?.to_bytes())
    }

    /// Collect the full body into memory, failing if it exceeds `limit` bytes.
    pub async fn to_bytes_limited(self, limit: usize) -> Result<Bytes, BoxError> {
        Ok(Limited::new(self, limit).collect().await?.to_bytes())
    }

    /// Collect the body as a UTF-8 string.
    pub async fn to_text(self) -> Result<String, BoxError> {
        let bytes = self.to_bytes().await?;
        Ok(String::from_utf8(bytes.to_vec())?)
    }
}

struct IdleTimeout<B> {
    body: B,
    idle: std::time::Duration,
    /// Runs only while waiting for the client.
    timer: Option<Pin<Box<tokio::time::Sleep>>>,
}

/// The client stopped sending the request body.
#[derive(Debug)]
pub(crate) struct StalledBody;

impl std::fmt::Display for StalledBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the client stopped sending the request body")
    }
}

impl std::error::Error for StalledBody {}

impl<B> HttpBody for IdleTimeout<B>
where
    B: HttpBody<Data = Bytes> + Unpin,
    B::Error: Into<BoxError>,
{
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        if let Poll::Ready(frame) = Pin::new(&mut self.body).poll_frame(cx) {
            self.timer = None;
            return Poll::Ready(frame.map(|f| f.map_err(Into::into)));
        }
        let idle = self.idle;
        let timer = self.timer.get_or_insert_with(|| Box::pin(tokio::time::sleep(idle)));
        std::task::ready!(timer.as_mut().poll(cx));
        Poll::Ready(Some(Err(StalledBody.into())))
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

impl Default for Body {
    fn default() -> Self {
        Self::empty()
    }
}

impl std::fmt::Debug for Body {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Body").finish_non_exhaustive()
    }
}

impl HttpBody for Body {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        Pin::new(&mut self.inner).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

impl From<Bytes> for Body {
    fn from(v: Bytes) -> Self {
        Body::new(Full::new(v))
    }
}
impl From<String> for Body {
    fn from(v: String) -> Self {
        Body::new(Full::new(Bytes::from(v)))
    }
}
impl From<&'static str> for Body {
    fn from(v: &'static str) -> Self {
        Body::new(Full::new(Bytes::from_static(v.as_bytes())))
    }
}
impl From<Vec<u8>> for Body {
    fn from(v: Vec<u8>) -> Self {
        Body::new(Full::new(Bytes::from(v)))
    }
}
impl From<&'static [u8]> for Body {
    fn from(v: &'static [u8]) -> Self {
        Body::new(Full::new(Bytes::from_static(v)))
    }
}
impl From<std::borrow::Cow<'static, str>> for Body {
    fn from(v: std::borrow::Cow<'static, str>) -> Self {
        match v {
            std::borrow::Cow::Borrowed(b) => b.into(),
            std::borrow::Cow::Owned(o) => o.into(),
        }
    }
}
impl From<()> for Body {
    fn from(_: ()) -> Self {
        Body::empty()
    }
}
impl From<hyper::body::Incoming> for Body {
    fn from(b: hyper::body::Incoming) -> Self {
        Body::new(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn collects_bytes() {
        let b = Body::from("hello");
        assert_eq!(b.to_bytes().await.ok(), Some(Bytes::from_static(b"hello")));
    }

    #[tokio::test]
    async fn stream_body() {
        let s = futures_util::stream::iter(vec![
            Ok::<_, std::io::Error>(Bytes::from("a")),
            Ok(Bytes::from("b")),
        ]);
        let b = Body::from_stream(s);
        assert_eq!(b.to_text().await.ok().as_deref(), Some("ab"));
    }

    #[tokio::test]
    async fn limit_enforced() {
        let b = Body::from("0123456789");
        assert!(b.to_bytes_limited(4).await.is_err());
    }
}
