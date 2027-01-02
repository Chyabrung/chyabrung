//! `multipart/form-data` extractor for forms and file uploads.

use super::{body_limit, FromRequest};
use crate::error::{Error, Result};
use crate::request::Request;
use bytes::Bytes;
use futures_util::StreamExt;
use http::header;
use std::path::Path as FsPath;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use tokio::io::AsyncWriteExt;

/// Multipart form extractor.
///
/// ```no_run
/// # use chyabrung_core::prelude::*;
/// async fn upload(mut form: Multipart) -> Result<String> {
///     while let Some(field) = form.next_field().await? {
///         if field.file_name().is_some() {
///             let saved = field.save_to_dir("uploads").await?;
///             return Ok(format!("saved {}", saved.display()));
///         }
///     }
///     Err(Error::bad_request("no file"))
/// }
/// ```
pub struct Multipart {
    inner: multer::Multipart<'static>,
}

impl std::fmt::Debug for Multipart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Multipart").finish_non_exhaustive()
    }
}

impl FromRequest for Multipart {
    async fn from_request(req: Request) -> Result<Self> {
        let ct = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| Error::bad_request("Missing Content-Type for multipart request"))?;
        let boundary = multer::parse_boundary(ct)
            .map_err(|e| Error::bad_request(format!("Invalid multipart request: {e}")))?;
        let limit = body_limit(&req) as u64;
        let stream = req.into_body().into_data_stream();
        let constraints = multer::Constraints::new()
            .size_limit(multer::SizeLimit::new().whole_stream(limit));
        Ok(Multipart { inner: multer::Multipart::with_constraints(stream, boundary, constraints) })
    }
}

type DataStream = futures_util::stream::BoxStream<'static, std::result::Result<Bytes, crate::body::BoxError>>;

/// What [`Tee`] has passed on so far.
#[derive(Default)]
struct Seen {
    chunks: Vec<Bytes>,
    error: Option<crate::body::BoxError>,
}

/// A stream that hands chunks from a shared source to the parser and keeps a
/// copy of each, so the body can be rebuilt after the parser stops early.
struct Tee {
    src: Arc<Mutex<Option<DataStream>>>,
    seen: Arc<Mutex<Seen>>,
}

impl futures_util::Stream for Tee {
    type Item = std::result::Result<Bytes, crate::body::BoxError>;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let mut src = self.src.lock().unwrap_or_else(|p| p.into_inner());
        let Some(s) = src.as_mut() else { return Poll::Ready(None) };
        let item = s.poll_next_unpin(cx);
        let mut seen = self.seen.lock().unwrap_or_else(|p| p.into_inner());
        match item {
            Poll::Ready(Some(Ok(chunk))) => {
                seen.chunks.push(chunk.clone());
                Poll::Ready(Some(Ok(chunk)))
            }
            // The error itself is for the handler, which answers by its kind.
            Poll::Ready(Some(Err(e))) => {
                let copy = std::io::Error::other(e.to_string());
                seen.error = Some(e);
                Poll::Ready(Some(Err(copy.into())))
            }
            other => other,
        }
    }
}

impl Multipart {
    /// Read a `multipart/form-data` request only as far as the text field
    /// `name` and return its value together with the request, whose body
    /// still holds every byte. Used to find a form's `_token` without
    /// buffering the files that follow it; put such fields first in forms.
    ///
    /// Gives `None` when the request is not multipart, the field is missing,
    /// or the body is malformed or larger than the body limit.
    pub async fn peek_field(req: Request, name: &str) -> (Option<String>, Request) {
        let (parts, body) = req.into_parts();
        let boundary = parts
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|ct| multer::parse_boundary(ct).ok());
        let Some(boundary) = boundary else { return (None, Request::from_parts(parts, body)) };
        let limit = crate::request::body_limit_of(&parts.extensions) as u64;
        let src: DataStream = body.into_data_stream();
        let src = Arc::new(Mutex::new(Some(src)));
        let seen = Arc::new(Mutex::new(Seen::default()));
        let mut value = None;
        {
            let tee = Tee { src: src.clone(), seen: seen.clone() };
            let constraints = multer::Constraints::new().size_limit(multer::SizeLimit::new().whole_stream(limit));
            let mut mp = multer::Multipart::with_constraints(tee, boundary, constraints);
            while let Ok(Some(field)) = mp.next_field().await {
                if field.name() == Some(name) {
                    value = field.text().await.ok();
                    break;
                }
            }
        }
        let rest = src.lock().unwrap_or_else(|p| p.into_inner()).take();
        let seen = std::mem::take(&mut *seen.lock().unwrap_or_else(|p| p.into_inner()));
        let failed = seen.error.map(Err::<Bytes, crate::body::BoxError>);
        let replay = futures_util::stream::iter(seen.chunks.into_iter().map(Ok::<Bytes, crate::body::BoxError>))
            .chain(futures_util::stream::iter(failed))
            .chain(rest.unwrap_or_else(|| Box::pin(futures_util::stream::empty())));
        (value, Request::from_parts(parts, crate::body::Body::from_stream(replay)))
    }

    /// The next field, or `None` when the form is exhausted.
    pub async fn next_field(&mut self) -> Result<Option<Field>> {
        self.inner
            .next_field()
            .await
            .map(|f| f.map(|inner| Field { inner }))
            .map_err(map_err)
    }
}

fn map_err(e: multer::Error) -> Error {
    match e {
        multer::Error::StreamSizeExceeded { .. } | multer::Error::FieldSizeExceeded { .. } => {
            Error::new(http::StatusCode::PAYLOAD_TOO_LARGE, e.to_string())
        }
        multer::Error::StreamReadFailed(e) if e.is::<crate::body::StalledBody>() => {
            Error::new(http::StatusCode::REQUEST_TIMEOUT, e.to_string())
        }
        other => Error::bad_request(format!("Invalid multipart body: {other}")),
    }
}

/// Removes the file unless all of it arrived.
struct Unfinished<'a>(Option<&'a FsPath>);

impl Drop for Unfinished<'_> {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// A single multipart field.
pub struct Field {
    inner: multer::Field<'static>,
}

impl std::fmt::Debug for Field {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Field").field("name", &self.name()).finish_non_exhaustive()
    }
}

/// The field's bytes in chunks, so a file can be streamed on:
/// `storage::write_stream("videos/1.mp4", field).await?`.
impl futures_util::Stream for Field {
    type Item = Result<Bytes>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.inner.poll_next_unpin(cx).map(|item| item.map(|r| r.map_err(map_err)))
    }
}

impl Field {
    /// The form field name.
    pub fn name(&self) -> Option<&str> {
        self.inner.name()
    }
    /// The uploaded file name, for file fields.
    pub fn file_name(&self) -> Option<&str> {
        self.inner.file_name()
    }
    /// The declared content type.
    pub fn content_type(&self) -> Option<String> {
        self.inner.content_type().map(|m| m.to_string())
    }
    /// Read the whole field into memory.
    pub async fn bytes(self) -> Result<Bytes> {
        self.inner.bytes().await.map_err(map_err)
    }
    /// Read the field as text.
    pub async fn text(self) -> Result<String> {
        self.inner.text().await.map_err(map_err)
    }
    /// Read the next chunk of the field.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>> {
        self.inner.chunk().await.map_err(map_err)
    }

    /// Stream the field to a file at `path`, returning the number of bytes
    /// written. An old file there is replaced once all of the new one arrived.
    pub async fn save(mut self, path: impl AsRef<FsPath>) -> Result<u64> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let partial = path.with_file_name(format!(".chy-partial-{}", uuid::Uuid::new_v4().simple()));
        let mut unfinished = Unfinished(Some(&partial));
        let mut file = tokio::fs::File::create(&partial).await?;
        let mut written = 0u64;
        while let Some(chunk) = self.chunk().await? {
            file.write_all(&chunk).await?;
            written += chunk.len() as u64;
        }
        file.flush().await?;
        drop(file.into_std().await);
        tokio::fs::rename(&partial, path).await?;
        unfinished.0 = None;
        Ok(written)
    }

    /// Save an uploaded file into `dir` under a random, collision-free name
    /// that keeps the original (sanitized) extension. Returns the full path.
    ///
    /// Extensions a browser would run as a page (`.html`, `.svg`, `.js`,
    /// `.xml`...) are dropped, so an uploaded file served back from your own
    /// domain cannot run scripts there. Check the type yourself when only
    /// some kinds of files (e.g. images) are allowed.
    pub async fn save_to_dir(self, dir: impl AsRef<FsPath>) -> Result<std::path::PathBuf> {
        let ext = self
            .file_name()
            .and_then(|n| FsPath::new(n).extension())
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .filter(|e| e.chars().all(|c| c.is_ascii_alphanumeric()) && e.len() <= 10)
            .filter(|e| !crate::static_files::is_active_extension(e))
            .map(|e| format!(".{e}"))
            .unwrap_or_default();
        let path = dir.as_ref().join(format!("{}{}", uuid::Uuid::new_v4().simple(), ext));
        self.save(&path).await?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::body::Body;

    #[tokio::test]
    async fn parses_fields_and_saves_file() {
        let body = "--XX\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nhello\r\n--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.txt\"\r\nContent-Type: text/plain\r\n\r\nfile-content\r\n--XX--\r\n";
        let req = http::Request::builder()
            .method("POST")
            .header("content-type", "multipart/form-data; boundary=XX")
            .body(Body::from(body))
            .unwrap();
        let mut mp = Multipart::from_request(req).await.unwrap();
        let f = mp.next_field().await.unwrap().unwrap();
        assert_eq!(f.name(), Some("title"));
        assert_eq!(f.text().await.unwrap(), "hello");
        let f = mp.next_field().await.unwrap().unwrap();
        assert_eq!(f.file_name(), Some("a.txt"));
        let dir = tempfile::tempdir().unwrap();
        let path = f.save_to_dir(dir.path()).await.unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "file-content");
        assert!(path.to_string_lossy().ends_with(".txt"));
        assert!(mp.next_field().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn peek_field_stops_early_and_keeps_the_whole_body() {
        let big = "x".repeat(200_000);
        let body = format!("--XX\r\nContent-Disposition: form-data; name=\"_token\"\r\n\r\nabc\r\n--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.bin\"\r\n\r\n{big}\r\n--XX--\r\n");
        // Deliver the body in small chunks, like a network connection does.
        let chunks: Vec<std::result::Result<Bytes, std::io::Error>> =
            body.as_bytes().chunks(4096).map(|c| Ok(Bytes::copy_from_slice(c))).collect();
        let req = http::Request::builder()
            .method("POST")
            .header("content-type", "multipart/form-data; boundary=XX")
            .body(Body::from_stream(futures_util::stream::iter(chunks)))
            .unwrap();
        let (token, req) = Multipart::peek_field(req, "_token").await;
        assert_eq!(token.as_deref(), Some("abc"));
        let rebuilt = req.into_body().to_bytes().await.unwrap();
        assert_eq!(rebuilt.len(), body.len());
        assert_eq!(&rebuilt[..], body.as_bytes());
    }

    fn stalled(start: &'static str) -> Request {
        let first = futures_util::stream::iter([Ok(Bytes::from(start))]);
        let then = futures_util::stream::once(async {
            tokio::task::yield_now().await;
            Err::<Bytes, crate::body::BoxError>(crate::body::StalledBody.into())
        });
        let body = Body::from_stream(first.chain(then));
        http::Request::builder().method("POST").header("content-type", "multipart/form-data; boundary=XX").body(body).unwrap()
    }

    #[tokio::test]
    async fn a_broken_upload_says_why_and_leaves_no_file() {
        let start = "--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.bin\"\r\n\r\nhalf of it";
        let (token, req) = Multipart::peek_field(stalled(start), "_token").await;
        assert_eq!(token, None);
        let error = Multipart::from_request(req).await.unwrap().next_field().await.err().unwrap();
        assert_eq!(error.status(), http::StatusCode::REQUEST_TIMEOUT);

        let field = Multipart::from_request(stalled(start)).await.unwrap().next_field().await.unwrap().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let error = field.save_to_dir(dir.path()).await.unwrap_err();
        assert_eq!(error.status(), http::StatusCode::REQUEST_TIMEOUT);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

        // An old file stays until the new one is complete.
        let old = dir.path().join("a.bin");
        std::fs::write(&old, "old").unwrap();
        let field = Multipart::from_request(stalled(start)).await.unwrap().next_field().await.unwrap().unwrap();
        field.save(&old).await.unwrap_err();
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "old");
        let body = Body::from(format!("{start}\r\n--XX--\r\n"));
        let req = http::Request::post("/").header("content-type", "multipart/form-data; boundary=XX").body(body).unwrap();
        let field = Multipart::from_request(req).await.unwrap().next_field().await.unwrap().unwrap();
        assert_eq!(field.save(&old).await.unwrap(), 10);
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "half of it");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn active_extensions_are_not_kept() {
        for name in ["x.html", "x.SVG", "x.js", "x.xhtml"] {
            let body = format!("--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\r\n<script>1</script>\r\n--XX--\r\n");
            let req = http::Request::builder()
                .method("POST")
                .header("content-type", "multipart/form-data; boundary=XX")
                .body(Body::from(body))
                .unwrap();
            let mut mp = Multipart::from_request(req).await.unwrap();
            let f = mp.next_field().await.unwrap().unwrap();
            let dir = tempfile::tempdir().unwrap();
            let path = f.save_to_dir(dir.path()).await.unwrap();
            assert!(path.extension().is_none(), "{name} kept its extension");
        }
    }
}
