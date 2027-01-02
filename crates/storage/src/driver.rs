//! What every kind of disk can do.

use bytes::Bytes;
use chyabrung_core::time::Timestamp;
use chyabrung_core::{Error, Result};
use futures_util::stream::{self, BoxStream, Stream, StreamExt};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

/// The file is not on the disk. `error.is::<NotFound>()` tells it apart
/// from other errors.
#[derive(Debug, Clone)]
pub struct NotFound {
    /// The path asked for.
    pub path: String,
}

impl fmt::Display for NotFound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "There is no file `{}` on the disk", self.path)
    }
}
impl std::error::Error for NotFound {}

pub(crate) fn not_found(path: &str) -> Error {
    NotFound { path: path.to_string() }.into()
}

/// The path can't be used: it starts with `/`, contains `..`, or leads
/// outside the disk.
#[derive(Debug, Clone)]
pub struct InvalidPath {
    /// The path given.
    pub path: String,
}

impl fmt::Display for InvalidPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "`{}` is not a valid storage path. Use a path inside the disk like `reports/may.csv`, without a leading `/` or `..`",
            self.path
        )
    }
}
impl std::error::Error for InvalidPath {}

pub(crate) fn invalid_path(path: &str) -> Error {
    Error::from(InvalidPath { path: path.to_string() }).with_status(chyabrung_core::reexports::http::StatusCode::BAD_REQUEST)
}

/// The file is larger than the most that may be read into memory.
#[derive(Debug, Clone)]
pub struct TooLarge {
    /// The path asked for.
    pub path: String,
    /// The limit in bytes.
    pub limit: u64,
}

impl fmt::Display for TooLarge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "`{}` is larger than {} bytes. Raise the limit with `get_with_limit`, or read it in chunks with `read_stream`",
            self.path, self.limit
        )
    }
}
impl std::error::Error for TooLarge {}

/// Some files could not be deleted; the others were.
#[derive(Debug)]
pub struct DeleteFailed {
    failures: Vec<(String, Error)>,
}

impl DeleteFailed {
    /// Each path still on the disk, and why.
    pub fn failures(&self) -> impl Iterator<Item = (&str, &Error)> {
        self.failures.iter().map(|(p, e)| (p.as_str(), e))
    }

    /// `Ok` when nothing failed.
    pub fn check(failures: Vec<(String, Error)>) -> Result<()> {
        if failures.is_empty() {
            Ok(())
        } else {
            Err(DeleteFailed { failures }.into())
        }
    }

    pub(crate) fn into_failures(e: &Error) -> Option<Vec<(String, Error)>> {
        let failed = e.downcast_ref::<DeleteFailed>()?;
        Some(failed.failures.iter().map(|(p, e)| (p.clone(), Error::new(e.status(), e.message()))).collect())
    }
}

impl fmt::Display for DeleteFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} file(s) could not be deleted", self.failures.len())?;
        for (path, e) in &self.failures {
            write!(f, "; `{path}`: {}", e.message())?;
        }
        Ok(())
    }
}
impl std::error::Error for DeleteFailed {}

fn valid(path: &str) -> bool {
    !path.contains(['\\', '\0', ':']) && path.split('/').all(|s| !s.is_empty() && s != "." && s != "..")
}

/// Check the path of a file.
pub(crate) fn file_path(path: &str) -> Result<&str> {
    if valid(path) {
        Ok(path)
    } else {
        Err(invalid_path(path))
    }
}

/// Check the path of a directory; empty means the whole disk.
pub(crate) fn dir_path(path: &str) -> Result<&str> {
    let dir = path.strip_suffix('/').unwrap_or(path);
    if path.is_empty() || valid(dir) {
        Ok(dir)
    } else {
        Err(invalid_path(path))
    }
}

pub(crate) fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// The type a file name suggests.
pub(crate) fn guess_type(path: &str) -> String {
    mime_guess::from_path(path).first_or_octet_stream().to_string()
}

/// What a file is, without its contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metadata {
    /// The size in bytes.
    pub size: u64,
    /// When the file was last written.
    pub last_modified: Timestamp,
    /// The type, like `text/csv`: told by the file's name or the storage
    /// service, never by its contents. Don't rely on it for security.
    pub content_type: String,
}

/// A file's bytes, in chunks.
pub struct ByteStream(BoxStream<'static, Result<Bytes>>);

impl ByteStream {
    /// Wrap a stream of chunks.
    pub fn new<E: Into<Error>>(stream: impl Stream<Item = std::result::Result<Bytes, E>> + Send + 'static) -> Self {
        Self(stream.map(|r| r.map_err(Into::into)).boxed())
    }

    /// The next chunk, or `None` at the end.
    pub async fn try_next(&mut self) -> Result<Option<Bytes>> {
        self.0.next().await.transpose()
    }

    /// Only the bytes `first` to `last`, counted from the start of this stream.
    pub(crate) fn part(self, first: u64, last: u64) -> Self {
        let left = last.saturating_sub(first).saturating_add(1);
        Self::new(stream::try_unfold((self, first, left), |(mut data, mut skip, left)| async move {
            if left == 0 {
                return Ok(None);
            }
            while let Some(mut chunk) = data.try_next().await? {
                let before = skip.min(chunk.len() as u64);
                skip -= before;
                chunk = chunk.split_off(before as usize);
                if !chunk.is_empty() {
                    chunk.truncate(usize::try_from(left).unwrap_or(usize::MAX));
                    let left = left - chunk.len() as u64;
                    return Ok::<_, Error>(Some((chunk, (data, skip, left))));
                }
            }
            Ok(None)
        }))
    }
}

impl fmt::Debug for ByteStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ByteStream")
    }
}

impl Stream for ByteStream {
    type Item = Result<Bytes>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_next_unpin(cx)
    }
}

/// An open file.
#[derive(Debug)]
pub struct FileStream {
    /// The contents, in chunks.
    pub stream: ByteStream,
    /// Size, type and time of the file.
    pub metadata: Metadata,
}

/// Paths on a disk, found as you go. Collect them with
/// [`try_collect`](Paths::try_collect) or take them one by one with
/// [`try_next`](Paths::try_next).
pub struct Paths(BoxStream<'static, Result<String>>);

impl Paths {
    /// Wrap a stream of paths.
    pub fn new(stream: impl Stream<Item = Result<String>> + Send + 'static) -> Self {
        Self(stream.boxed())
    }

    /// Paths that are all found at once.
    pub fn once(find: impl std::future::Future<Output = Result<Vec<String>>> + Send + 'static) -> Self {
        Self::new(stream::once(find).flat_map(|found| {
            let (paths, error) = match found {
                Ok(p) => (p, None),
                Err(e) => (Vec::new(), Some(Err(e))),
            };
            stream::iter(paths.into_iter().map(Ok).chain(error))
        }))
    }

    /// The next path, or `None` at the end.
    pub async fn try_next(&mut self) -> Result<Option<String>> {
        self.0.next().await.transpose()
    }

    /// Every path: `let files: Vec<String> = storage::files("reports")?.try_collect().await?;`
    pub async fn try_collect<C: Default + Extend<String>>(mut self) -> Result<C> {
        let mut all = C::default();
        while let Some(path) = self.try_next().await? {
            all.extend([path]);
        }
        Ok(all)
    }
}

impl fmt::Debug for Paths {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Paths")
    }
}

impl Stream for Paths {
    type Item = Result<String>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_next_unpin(cx)
    }
}

/// How a browser should treat a file it fetches.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileOptions {
    /// `Content-Disposition`, or `None` to leave it to the browser.
    pub disposition: Option<String>,
    /// `Content-Type`, or `None` for the file's own.
    pub content_type: Option<String>,
}

/// Lets a browser upload one file straight to the disk: send the file as
/// the body of a `method` request to `url` with exactly these `headers`.
/// It turns into JSON as it is, so a handler can return `Json(upload)`.
#[derive(Debug, Clone, Serialize)]
pub struct TemporaryUpload {
    /// Where to send the file.
    pub url: String,
    /// The method, `PUT`.
    pub method: String,
    /// Headers the request must have.
    pub headers: BTreeMap<String, String>,
}

/// Where a [`Disk`](crate::Disk) keeps its files. Implement it to add your
/// own kind of storage, and use it with [`Disk::custom`](crate::Disk::custom).
///
/// Paths are already checked: relative, with no `..` or empty parts. A
/// directory can be empty, meaning the whole disk. A missing file must be
/// reported as [`NotFound`], except by the delete methods, where it is fine.
#[async_trait::async_trait]
pub trait Driver: Send + Sync + 'static {
    /// Open a file.
    async fn read(&self, path: &str) -> Result<FileStream>;
    /// The bytes `first` to `last` (both included) of a file, for videos that
    /// seek and downloads that resume. Both are inside the file.
    async fn read_range(&self, path: &str, first: u64, last: u64) -> Result<ByteStream> {
        Ok(self.read(path).await?.stream.part(first, last))
    }
    /// Write a file, replacing any old one.
    async fn write(&self, path: &str, data: Bytes, content_type: &str) -> Result<()>;
    /// Write a file from a stream. When the stream fails, no partial file
    /// may be left behind.
    async fn write_stream(&self, path: &str, data: ByteStream, content_type: &str) -> Result<()>;
    /// Size, type and time of a file.
    async fn metadata(&self, path: &str) -> Result<Metadata>;
    /// Delete a file.
    async fn delete(&self, path: &str) -> Result<()>;
    /// Files in a directory, and in its subdirectories if `nested`.
    fn files(&self, dir: &str, nested: bool) -> Paths;
    /// Subdirectories of a directory, and theirs if `nested`.
    fn directories(&self, dir: &str, nested: bool) -> Paths;
    /// Create a directory and its parents.
    async fn make_directory(&self, dir: &str) -> Result<()>;
    /// Delete a directory with everything in it.
    async fn delete_directory(&self, dir: &str) -> Result<()>;
    /// The public URL of a file.
    async fn url(&self, path: &str) -> Result<String>;
    /// A URL that works for `expires`. A driver that can't make one must
    /// return an error, never a permanent URL.
    async fn temporary_url(&self, path: &str, expires: Duration, options: &FileOptions) -> Result<String>;
    /// A URL a file can be uploaded to for `expires`.
    async fn temporary_upload_url(&self, path: &str, expires: Duration, content_type: Option<&str>) -> Result<TemporaryUpload>;

    /// Copy a file within the disk.
    async fn copy(&self, from: &str, to: &str) -> Result<()> {
        let file = self.read(from).await?;
        self.write_stream(to, file.stream, &file.metadata.content_type).await
    }

    /// Move a file within the disk. The two paths differ.
    async fn move_to(&self, from: &str, to: &str) -> Result<()> {
        self.copy(from, to).await?;
        self.delete(from).await
    }

    /// Delete several files, trying all of them before failing with
    /// [`DeleteFailed`].
    async fn delete_many(&self, paths: &[String]) -> Result<()> {
        let mut failures = Vec::new();
        for path in paths {
            if let Err(e) = self.delete(path).await {
                failures.push((path.clone(), e));
            }
        }
        DeleteFailed::check(failures)
    }

    /// Where a file is on this machine, for disks that keep real files.
    /// Empty means the disk's root.
    fn path(&self, path: &str) -> Option<PathBuf> {
        let _ = path;
        None
    }

    /// Every place this path can lead to, each written in one way only, like
    /// `s3:host/bucket/key`. Two disks that give the same place share the
    /// file, so moving it between them must not delete it.
    fn places(&self, path: &str) -> Vec<String> {
        let _ = path;
        Vec::new()
    }

    /// The S3 bucket behind the disk, if there is one.
    fn s3_bucket(&self) -> Option<crate::S3Bucket> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_checked() {
        for ok in ["a", "a/b.txt", "a b/ü.txt", ".hidden", "a..b/c"] {
            assert!(file_path(ok).is_ok(), "{ok}");
        }
        for bad in ["", "/a", "a/", "../a", "a/../b", "a//b", "./a", "a\\b", "C:/x", "a\0"] {
            assert!(file_path(bad).unwrap_err().is::<InvalidPath>(), "{bad:?}");
        }
        assert_eq!(dir_path("").unwrap(), "");
        assert_eq!(dir_path("a/b/").unwrap(), "a/b");
        assert!(dir_path("/").is_err());
    }
}
