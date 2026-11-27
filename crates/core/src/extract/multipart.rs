//! `multipart/form-data` extractor for forms and file uploads.

use super::{body_limit, FromRequest};
use crate::error::{Error, Result};
use crate::request::Request;
use bytes::Bytes;
use futures_util::StreamExt;
use http::header;
use http_body_util::BodyStream;
use std::path::Path as FsPath;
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
        let stream = BodyStream::new(req.into_body()).filter_map(|frame| async move {
            match frame {
                Ok(f) => f.into_data().ok().map(Ok::<Bytes, crate::body::BoxError>),
                Err(e) => Some(Err(e)),
            }
        });
        let constraints = multer::Constraints::new()
            .size_limit(multer::SizeLimit::new().whole_stream(limit));
        Ok(Multipart { inner: multer::Multipart::with_constraints(stream, boundary, constraints) })
    }
}

impl Multipart {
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
        other => Error::bad_request(format!("Invalid multipart body: {other}")),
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

    /// Stream the field to a file at `path`, returning the number of bytes written.
    pub async fn save(mut self, path: impl AsRef<FsPath>) -> Result<u64> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let mut file = tokio::fs::File::create(path).await?;
        let mut written = 0u64;
        while let Some(chunk) = self.chunk().await? {
            file.write_all(&chunk).await?;
            written += chunk.len() as u64;
        }
        file.flush().await?;
        Ok(written)
    }

    /// Save an uploaded file into `dir` under a random, collision-free name
    /// that keeps the original (sanitized) extension. Returns the full path.
    pub async fn save_to_dir(self, dir: impl AsRef<FsPath>) -> Result<std::path::PathBuf> {
        let ext = self
            .file_name()
            .and_then(|n| FsPath::new(n).extension())
            .and_then(|e| e.to_str())
            .filter(|e| e.chars().all(|c| c.is_ascii_alphanumeric()) && e.len() <= 10)
            .map(|e| format!(".{}", e.to_ascii_lowercase()))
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
}
