//! Files as responses, and local disks served over HTTP.

use crate::config::Filesystems;
use crate::disk::Disk;
use crate::driver::{file_path, ByteStream, FileOptions, Metadata, NotFound};
use crate::signing::Grant;
use chyabrung_core::duration::Lifetime;
use chyabrung_core::extract::unreadable_body;
use chyabrung_core::reexports::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use chyabrung_core::static_files::{parse_range, range_asked};
use chyabrung_core::{App, Body, Error, IntoResponse, Request, RequestExt, Response, Result};
use bytes::Bytes;
use futures_util::StreamExt;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// A file on its way to the browser, made by `storage::download` (saved) or
/// `storage::response` (shown). Return it from a handler; a missing file
/// becomes a `404`.
#[derive(Debug, Clone)]
#[must_use = "return it from a handler, or call `.temporary_url(..)`"]
pub struct FileResponse {
    disk: Disk,
    path: String,
    inline: bool,
    name: Option<String>,
    content_type: Option<String>,
}

impl FileResponse {
    pub(crate) fn new(disk: Disk, path: &str, inline: bool) -> Self {
        Self { disk, path: path.into(), inline, name: None, content_type: None }
    }

    /// The file name the browser suggests.
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Send this `Content-Type` instead of the file's own.
    pub fn content_type(mut self, content_type: impl Into<String>) -> Self {
        self.content_type = Some(content_type.into());
        self
    }

    fn options(&self) -> FileOptions {
        let name = self.name.as_deref().unwrap_or_else(|| self.path.rsplit('/').next().unwrap_or("file"));
        FileOptions { disposition: Some(disposition(self.inline, name)), content_type: self.content_type.clone() }
    }

    /// A URL that gives the file this way for a while.
    pub async fn temporary_url(&self, expires: impl Lifetime) -> Result<String> {
        self.disk.driver.temporary_url(&self.path, expires.time_left(), &self.options()).await
    }
}

fn disposition(inline: bool, name: &str) -> String {
    let kind = if inline { "inline" } else { "attachment" };
    let plain: String = name.chars().map(|c| if matches!(c, ' '..='~') && !matches!(c, '"' | '\\' | '%' | '/') { c } else { '_' }).collect();
    if plain == name {
        format!("{kind}; filename=\"{plain}\"")
    } else {
        format!("{kind}; filename=\"{plain}\"; filename*=UTF-8''{}", utf8_percent_encode(name, NON_ALPHANUMERIC))
    }
}

impl IntoResponse for FileResponse {
    fn into_response(self) -> Response {
        chyabrung_core::response::later(async move { send(&self.disk, &self.path, self.options()).await })
    }
}

/// Types a browser runs as a page.
fn is_page(content_type: &str) -> bool {
    let mime = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    ["html", "svg", "xml", "javascript", "ecmascript"].iter().any(|t| mime.contains(t))
}

/// The bytes the browser asks for (`Range: bytes=0-499`), which is how videos
/// seek. `Err`: nothing of it is in the file.
fn part_asked(asked: &HeaderMap, file: &Metadata) -> Option<std::result::Result<(u64, u64), ()>> {
    let range = asked.get(header::RANGE)?.to_str().ok()?;
    // The file changed since the browser got its first part: send all of it.
    if asked.get(header::IF_RANGE).is_some_and(|since| since.as_bytes() != http_date(file).as_bytes()) {
        return None;
    }
    // Without a known size there are no parts.
    if file.size == 0 {
        return None;
    }
    parse_range(range, file.size)
}

/// Names one version of one file. The place is in it, because one address can
/// give each visitor another file.
fn version(disk: &Disk, path: &str, options: &FileOptions, file: &Metadata) -> String {
    let changed = file.last_modified.as_millisecond();
    let all = format!("{:?}", (disk.driver.places(path), path, options, file.size, changed));
    format!("W/\"{}\"", &crate::sigv4::sha256_hex(all.as_bytes())[..32])
}

fn http_date(file: &Metadata) -> String {
    file.last_modified.format("%a, %d %b %Y %H:%M:%S GMT")
}

async fn send(disk: &Disk, path: &str, options: FileOptions) -> Response {
    match answer(disk, path, options).await {
        Ok(res) => res,
        Err(e) if e.is::<NotFound>() => Error::not_found("File not found").into_response(),
        Err(e) => e.into_response(),
    }
}

async fn answer(disk: &Disk, path: &str, options: FileOptions) -> Result<Response> {
    let asked = range_asked();
    let mut part = None;
    if asked.contains_key(header::RANGE) {
        let file = disk.metadata(path).await?;
        part = part_asked(&asked, &file).map(|range| (range, file));
    }
    let (status, stream, metadata, length, range) = match part {
        None => {
            let file = disk.read_stream(path).await?;
            let size = file.metadata.size;
            (StatusCode::OK, file.stream, file.metadata, size, None)
        }
        Some((Ok((first, last)), file)) => {
            let stream = disk.driver.read_range(path, first, last).await?;
            let range = format!("bytes {first}-{last}/{}", file.size);
            (StatusCode::PARTIAL_CONTENT, stream, file, last - first + 1, Some(range))
        }
        Some((Err(()), file)) => {
            let range = format!("bytes */{}", file.size);
            (StatusCode::RANGE_NOT_SATISFIABLE, ByteStream::new(futures_util::stream::empty::<Result<Bytes>>()), file, 0, Some(range))
        }
    };
    let etag = version(disk, path, &options, &metadata);
    let content_type = options.content_type.unwrap_or_else(|| metadata.content_type.clone());
    let chunks = stream.map(|r| r.map_err(|e| std::io::Error::other(e.message().to_string())));
    let mut res = Response::new(Body::from_stream(chunks));
    *res.status_mut() = status;
    let h = res.headers_mut();
    let mut set = |name, value: &str| {
        if let Ok(v) = HeaderValue::from_str(value) {
            h.insert(name, v);
        }
    };
    set(header::CONTENT_TYPE, &content_type);
    // Some services don't tell the size, which then looks like 0.
    if length > 0 || status == StatusCode::RANGE_NOT_SATISFIABLE {
        set(header::CONTENT_LENGTH, &length.to_string());
    }
    set(header::ACCEPT_RANGES, "bytes");
    if let Some(range) = &range {
        set(header::CONTENT_RANGE, range);
    }
    set(header::LAST_MODIFIED, &http_date(&metadata));
    // A browser that has this version gets a short `304` answer.
    set(header::ETAG, &etag);
    set(header::CACHE_CONTROL, "private, no-cache");
    set(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    if let Some(d) = &options.disposition {
        set(header::CONTENT_DISPOSITION, d);
    }
    if is_page(&content_type) {
        set(header::CONTENT_SECURITY_POLICY, "sandbox");
    }
    Ok(res)
}

/// Where a file of a public disk is, for `image()`. Links out of the disk
/// are refused here too.
fn public_file(disk: &str, path: &str) -> Option<PathBuf> {
    let disk = Filesystems::current().disk(disk).ok()?;
    let file = disk.path(file_path(path).ok()?).ok()??;
    let root = std::fs::canonicalize(disk.path("").ok()??).ok()?;
    std::fs::canonicalize(&file).ok()?.starts_with(root).then_some(file)
}

/// Adds `.storage(...)` to [`App`].
pub trait StorageApp {
    /// Use these disks, and serve the ones that have a mount path:
    ///
    /// ```
    /// use chyabrung_core::App;
    /// use chyabrung_storage::{Filesystems, StorageApp};
    ///
    /// let app = App::new().storage(Filesystems::from_env());
    /// ```
    ///
    /// A route of your own at the same path goes first.
    fn storage(self, disks: Filesystems) -> Self;
}

impl StorageApp for App {
    fn storage(self, disks: Filesystems) -> Self {
        let mut app = self;
        for (name, mount) in disks.mounts() {
            let name: Arc<str> = name.into();
            let shared = name.clone();
            let endpoint = Arc::new(move |req: Request| {
                let name = name.clone();
                let (public, max_upload) = (mount.public, mount.max_upload);
                let fut: futures_util::future::BoxFuture<'static, Response> =
                    Box::pin(async move { serve(&name, public, max_upload, req).await.unwrap_or_else(Error::into_response) });
                fut
            });
            app = app.mount(&mount.prefix, endpoint);
            if mount.public {
                app = app.mounted_files(&mount.prefix, move |path| public_file(&shared, path));
            }
        }
        app.state(disks)
    }
}

/// Answer a request to a mounted disk.
async fn serve(name: &str, public: bool, max_upload: u64, req: Request) -> Result<Response> {
    let missing = || Error::not_found("File not found");
    let path = req.param("path").unwrap_or_default().to_string();
    file_path(&path).map_err(|_| missing())?;
    let query: HashMap<String, String> = serde_urlencoded::from_str(req.uri().query().unwrap_or("")).unwrap_or_default();
    let method = match *req.method() {
        Method::GET | Method::HEAD => "GET",
        Method::PUT => "PUT",
        _ => return Err(Error::new(StatusCode::METHOD_NOT_ALLOWED, "Files can be read (GET) or uploaded (PUT)")),
    };

    let disk = Filesystems::current().disk(name)?;
    let mut grant = Grant { disk: name, method, path: &path, options: FileOptions::default() };
    let granted = if query.contains_key("signature") {
        if !grant.verify(&query)? {
            return Err(Error::forbidden("This link is not valid or has expired"));
        }
        true
    } else {
        false
    };
    let options = grant.options;

    if method == "PUT" {
        if !granted {
            return Err(Error::forbidden("Uploads need a link made with `temporary_upload_url`"));
        }
        if let Some(expected) = &options.content_type {
            if req.header("content-type") != Some(expected.as_str()) {
                return Err(Error::forbidden(format!("The upload must have the header `Content-Type: {expected}`")));
            }
        }
        let too_large = move || Error::new(StatusCode::PAYLOAD_TOO_LARGE, format!("The file is larger than {max_upload} bytes"));
        if req.header("content-length").and_then(|v| v.parse::<u64>().ok()).is_some_and(|n| n > max_upload) {
            return Err(too_large());
        }
        // The length may be missing, so count what arrives too.
        // `refused` keeps what the client did wrong: it is not a failure of the disk.
        let refused = Arc::new(Mutex::new(None));
        let (mut left, reason) = (max_upload, refused.clone());
        let body = req.into_body().into_data_stream().map(move |r| {
            let checked = r.map_err(|e| unreadable_body(&e)).and_then(|chunk| {
                left = left.checked_sub(chunk.len() as u64).ok_or_else(too_large)?;
                Ok(chunk)
            });
            checked.map_err(|e| {
                let stopped = std::io::Error::other(e.message().to_string());
                *reason.lock().unwrap_or_else(|p| p.into_inner()) = Some(e);
                stopped
            })
        });
        let saved = disk.driver.write_stream(&path, ByteStream::new(body), options.content_type.as_deref().unwrap_or("")).await;
        if let Some(e) = refused.lock().unwrap_or_else(|p| p.into_inner()).take() {
            return Err(e);
        }
        saved?;
        return Ok(StatusCode::OK.into_response());
    }

    if !granted && !public {
        return Err(Error::forbidden("This file needs a temporary link"));
    }
    let mut res = if granted {
        send(&disk, &path, options).await
    } else {
        // The check for links out of the disk happens here.
        let file = disk.metadata(&path).await.map_err(|e| if e.is::<NotFound>() { missing() } else { e })?;
        let root = disk.path("")?.ok_or_else(missing)?;
        let mut res = chyabrung_core::static_files::serve_file(&root, &path, req.headers()).await;
        if is_page(&file.content_type) {
            res.headers_mut().insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("sandbox"));
        }
        res
    };
    if req.method() == Method::HEAD {
        *res.body_mut() = Body::empty();
    }
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_quoted_safely() {
        assert_eq!(disposition(false, "Invoice 1.pdf"), "attachment; filename=\"Invoice 1.pdf\"");
        assert_eq!(disposition(true, "é\"\r\n.pdf"), "inline; filename=\"____.pdf\"; filename*=UTF-8''%C3%A9%22%0D%0A%2Epdf");
    }
}
