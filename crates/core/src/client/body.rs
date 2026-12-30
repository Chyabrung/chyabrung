//! What a request sends: bytes, forms, files and attachments.

use crate::client::Error;
use crate::extract::UploadedFile;
use bytes::Bytes;
use futures_util::stream::{BoxStream, Stream, StreamExt};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Mutex;
use std::task::{Context, Poll};
use tokio::io::AsyncReadExt;

/// A file to send with [`attach`](crate::client::PendingRequest::attach).
///
/// ```no_run
/// use chyabrung_core::client::{self as client, Attachment};
///
/// # async fn run(csv: Vec<u8>) -> chyabrung_core::Result<()> {
/// client::post("https://api.example.com/reports")
///     .attach("report", Attachment::from_path("storage/reports/q3.pdf"))
///     .attach("data", Attachment::from_data(csv, "q3.csv"))
///     .form([("quarter", "Q3")])
///     .await?;
/// # Ok(()) }
/// ```
#[derive(Debug, Clone)]
pub struct Attachment {
    source: Source,
    name: String,
    mime: Option<String>,
}

#[derive(Clone)]
pub(crate) enum Source {
    Data(Bytes),
    File(PathBuf),
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Source::Data(d) => write!(f, "{} bytes", d.len()),
            Source::File(p) => p.fmt(f),
        }
    }
}

impl Attachment {
    /// A file from disk, read while it is sent. A relative path starts at
    /// the project folder.
    pub fn from_path(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
        Self { source: Source::File(path.to_path_buf()), name, mime: None }
    }

    /// Data you already have, sent under this file name.
    pub fn from_data(data: impl Into<Bytes>, filename: impl Into<String>) -> Self {
        Self { source: Source::Data(data.into()), name: filename.into(), mime: None }
    }

    /// Send it under another file name.
    pub fn named(mut self, filename: impl Into<String>) -> Self {
        self.name = filename.into();
        self
    }

    /// Set the type, which otherwise comes from the file name.
    pub fn mime(mut self, mime_type: impl Into<String>) -> Self {
        self.mime = Some(mime_type.into());
        self
    }

    fn mime_type(&self) -> String {
        self.mime.clone().unwrap_or_else(|| mime_guess::from_path(&self.name).first_or_octet_stream().to_string())
    }
}

/// A file a visitor uploaded, to pass it on with its name and type.
impl From<&UploadedFile> for Attachment {
    fn from(file: &UploadedFile) -> Self {
        Self {
            source: Source::Data(file.bytes().clone()),
            name: file.client_name().to_string(),
            mime: file.client_mime_type().map(str::to_string),
        }
    }
}

/// A file a faked request sent (see [`Request::files`](crate::client::Request::files)).
#[derive(Debug, Clone)]
pub struct SentFile {
    field: String,
    name: String,
    mime: String,
    data: Bytes,
}

impl SentFile {
    /// The form field.
    pub fn field(&self) -> &str {
        &self.field
    }
    /// The file name.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// The type, e.g. `application/pdf`.
    pub fn mime(&self) -> &str {
        &self.mime
    }
    /// The content.
    pub fn bytes(&self) -> &[u8] {
        &self.data
    }
}

/// The body as it was asked for.
#[derive(Debug, Clone, Default)]
pub(crate) enum Payload {
    #[default]
    Empty,
    Form(Vec<(String, String)>),
    Raw(Source, String),
}

/// The body as it is sent. Files are opened again for every attempt.
#[derive(Clone)]
pub(crate) struct Body {
    parts: Vec<Source>,
    pub(crate) content_type: Option<String>,
    pub(crate) multipart: bool,
}

impl Body {
    pub(crate) fn new(payload: &Payload, attachments: &[(String, Attachment)]) -> Result<Self, Error> {
        if !attachments.is_empty() {
            let fields = match payload {
                Payload::Empty => &[][..],
                Payload::Form(fields) => fields,
                Payload::Raw(..) => return Err(Error::invalid("Send other values next to `attach` with `form`: a request with files can't also have a `json` or `body`")),
            };
            return multipart(fields, attachments);
        }
        Ok(match payload {
            Payload::Empty => Self { parts: vec![], content_type: None, multipart: false },
            Payload::Form(fields) => {
                let text = serde_urlencoded::to_string(fields).map_err(|e| Error::invalid(e.to_string()))?;
                let content_type = Some("application/x-www-form-urlencoded".into());
                Self { parts: vec![Source::Data(text.into())], content_type, multipart: false }
            }
            Payload::Raw(source, content_type) => {
                Self { parts: vec![source.clone()], content_type: Some(content_type.clone()), multipart: false }
            }
        })
    }

    pub(crate) async fn into_transport(self) -> Result<Option<reqwest::Body>, Error> {
        match &self.parts[..] {
            [] => return Ok(None),
            [Source::Data(data)] => return Ok(Some(data.clone().into())),
            _ => {}
        }
        let mut left = 0;
        let mut streams = Vec::new();
        for part in self.parts {
            match part {
                Source::Data(data) => {
                    left += data.len() as u64;
                    streams.push(futures_util::stream::iter([Ok(data)]).boxed());
                }
                Source::File(path) => {
                    let (file, len) = open(&path).await?;
                    left += len;
                    streams.push(read(file, len));
                }
            }
        }
        let stream = futures_util::stream::iter(streams).flatten().boxed();
        Ok(Some(reqwest::Body::wrap(Sized { left, stream: Mutex::new(stream) })))
    }

    /// Everything in memory, for faked requests.
    pub(crate) async fn into_bytes(self) -> Result<Bytes, Error> {
        if let [Source::Data(data)] = &self.parts[..] {
            return Ok(data.clone());
        }
        let mut all = Vec::new();
        for part in &self.parts {
            all.extend_from_slice(&load(part).await?);
        }
        Ok(all.into())
    }
}

fn cannot_read(path: &Path, e: std::io::Error) -> Error {
    Error::invalid(format!("Can't read the file {}: {e}", path.display()))
}

async fn open(path: &Path) -> Result<(tokio::fs::File, u64), Error> {
    let file = tokio::fs::File::open(path).await.map_err(|e| cannot_read(path, e))?;
    let len = file.metadata().await.map_err(|e| cannot_read(path, e))?.len();
    Ok((file, len))
}

fn read(file: tokio::fs::File, len: u64) -> BoxStream<'static, std::io::Result<Bytes>> {
    // Exactly the announced length, even if the file grows meanwhile.
    futures_util::stream::try_unfold(file.take(len), |mut file| async move {
        let mut buf = Vec::with_capacity(64 * 1024);
        let n = (&mut file).take(64 * 1024).read_to_end(&mut buf).await?;
        Ok((n > 0).then(|| (Bytes::from(buf), file)))
    })
    .boxed()
}

async fn load(source: &Source) -> Result<Bytes, Error> {
    match source {
        Source::Data(data) => Ok(data.clone()),
        Source::File(path) => tokio::fs::read(path).await.map(Bytes::from).map_err(|e| cannot_read(path, e)),
    }
}

pub(crate) async fn sent_files(attachments: &[(String, Attachment)]) -> Result<Vec<SentFile>, Error> {
    let mut files = Vec::new();
    for (field, a) in attachments {
        files.push(SentFile { field: field.clone(), name: a.name.clone(), mime: a.mime_type(), data: load(&a.source).await? });
    }
    Ok(files)
}

/// Form fields as JSON; a repeated field becomes a list.
pub(crate) fn fields_as_json(fields: &[(String, String)]) -> Value {
    let mut map = Map::new();
    for (name, value) in fields {
        let value = Value::String(value.clone());
        match map.get_mut(name) {
            None => {
                map.insert(name.clone(), value);
            }
            Some(Value::Array(all)) => all.push(value),
            Some(one) => *one = Value::Array(vec![one.take(), value]),
        }
    }
    Value::Object(map)
}

fn multipart(fields: &[(String, String)], attachments: &[(String, Attachment)]) -> Result<Body, Error> {
    let boundary = format!("chyabrung-{}", uuid::Uuid::new_v4().simple());
    // A quote or line break in a name must not end the header.
    let quoted = |s: &str| s.replace('"', "%22").replace('\r', "%0D").replace('\n', "%0A");
    let mut parts = Vec::new();
    for (name, value) in fields {
        let part = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{value}\r\n", quoted(name));
        parts.push(Source::Data(part.into()));
    }
    for (name, a) in attachments {
        let mime = a.mime_type();
        if mime.contains(['\r', '\n']) {
            return Err(Error::invalid(format!("The type of the attachment `{name}` has a line break in it")));
        }
        let head = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: {mime}\r\n\r\n",
            quoted(name),
            quoted(&a.name)
        );
        parts.extend([Source::Data(head.into()), a.source.clone(), Source::Data("\r\n".into())]);
    }
    parts.push(Source::Data(format!("--{boundary}--\r\n").into()));
    Ok(Body { parts, content_type: Some(format!("multipart/form-data; boundary={boundary}")), multipart: true })
}

/// A stream whose total length is known, so it is sent with `Content-Length`.
struct Sized {
    left: u64,
    // The transport wants `Sync`, which file streams are not.
    stream: Mutex<BoxStream<'static, std::io::Result<Bytes>>>,
}

impl http_body::Body for Sized {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<std::io::Result<http_body::Frame<Bytes>>>> {
        let stream = self.stream.get_mut().unwrap_or_else(|e| e.into_inner());
        let next = Pin::new(stream).poll_next(cx);
        if let Poll::Ready(Some(Ok(chunk))) = &next {
            self.left = self.left.saturating_sub(chunk.len() as u64);
        }
        next.map_ok(http_body::Frame::data)
    }

    fn is_end_stream(&self) -> bool {
        self.left == 0
    }

    fn size_hint(&self) -> http_body::SizeHint {
        http_body::SizeHint::with_exact(self.left)
    }
}
