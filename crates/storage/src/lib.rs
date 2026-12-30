//! # chyabrung-storage
//!
//! Files on local disk, Amazon S3, Cloudflare R2 or any S3-compatible
//! service, all used the same way.
//!
//! ```no_run
//! use chyabrung_core::duration::DurationExt;
//! use chyabrung_storage as storage; // `chyabrung::storage` in an app
//!
//! # async fn run() -> chyabrung_core::Result<()> {
//! storage::put("reports/monthly.csv", "name,total\nAnn,42\n").await?;
//! let report = storage::get("reports/monthly.csv").await?;
//!
//! let url = storage::disk("public")?.url("avatars/1.png").await?;
//! let link = storage::temporary_url("invoices/7.pdf", 5.minutes()).await?;
//! # Ok(()) }
//! ```
//!
//! These functions use the default disk, named by `FILESYSTEM_DISK` in
//! `.env`. [`disk`] gives another one:
//!
//! | disk | files are in | who can read them |
//! |---|---|---|
//! | `local` (default) | `storage/app/private` | your handlers, and temporary URLs |
//! | `public` | `storage/app/public` | everyone, at `/storage` |
//! | `s3` | the bucket in the `AWS_*` settings | as the bucket says |
//!
//! Add more with [`Filesystems`].

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod config;
mod credentials;
mod disk;
mod driver;
mod fake;
mod local;
mod read_through;
mod response;
mod s3;
mod signing;
mod sigv4;
mod upload;

pub use bytes::Bytes;
pub use config::{DiskConfig, Filesystems, LocalDisk, ReadThroughDisk};
pub use disk::{Contents, Disk, MAX_IN_MEMORY};
pub use driver::{
    ByteStream, DeleteFailed, Driver, FileOptions, FileStream, InvalidPath, Metadata, NotFound, Paths, TemporaryUpload, TooLarge,
};
pub use fake::{fake, FakeDisk};
pub use response::{FileResponse, StorageApp};
pub use s3::{S3Bucket, S3Disk, S3Request, S3Response};
pub use upload::{Store, StoreUpload};

use chyabrung_core::duration::Lifetime;
use chyabrung_core::time::Timestamp;
use chyabrung_core::{Error, Result};
use futures_util::Stream;
use serde::de::DeserializeOwned;
use std::path::PathBuf;

/// The disk named `name`: `storage::disk("s3")?.put("a.txt", "hi").await?`.
pub fn disk(name: &str) -> Result<Disk> {
    Filesystems::current().disk(name)
}

/// The disk named by `FILESYSTEM_DISK`, which the functions here use.
pub fn default_disk() -> Result<Disk> {
    Filesystems::current().default_disk()
}

/// A disk that isn't in the configuration, such as a folder given on the
/// command line: `storage::build(LocalDisk::new("/var/imports"))?`. A local
/// one has no URLs.
pub fn build(disk: impl Into<DiskConfig>) -> Result<Disk> {
    Filesystems::current().build(disk.into())
}

/// Write a file from a stream of chunks, for files too large for memory.
/// When the stream fails, the old file (if any) stays.
pub async fn write_stream<S, E>(path: &str, stream: S) -> Result<()>
where
    S: Stream<Item = std::result::Result<Bytes, E>> + Send + 'static,
    E: Into<Error>,
{
    default_disk()?.write_stream(path, stream).await
}

/// The contents of a file of up to 8 MiB.
pub async fn get(path: &str) -> Result<Bytes> {
    default_disk()?.get(path).await
}

/// The contents of a file of up to `limit` bytes.
pub async fn get_with_limit(path: &str, limit: u64) -> Result<Bytes> {
    default_disk()?.get_with_limit(path, limit).await
}

/// The contents of a text file.
pub async fn get_string(path: &str) -> Result<String> {
    default_disk()?.get_string(path).await
}

/// Read a JSON file into any type that implements `Deserialize`.
pub async fn json<T: DeserializeOwned>(path: &str) -> Result<T> {
    default_disk()?.json(path).await
}

/// Read a file in chunks, for files too large for memory.
pub async fn read_stream(path: &str) -> Result<FileStream> {
    default_disk()?.read_stream(path).await
}

/// Whether the file is there.
pub async fn exists(path: &str) -> Result<bool> {
    default_disk()?.exists(path).await
}

/// Whether the file is not there.
pub async fn missing(path: &str) -> Result<bool> {
    default_disk()?.missing(path).await
}

/// The size in bytes.
pub async fn size(path: &str) -> Result<u64> {
    default_disk()?.size(path).await
}

/// When the file was last written.
pub async fn last_modified(path: &str) -> Result<Timestamp> {
    default_disk()?.last_modified(path).await
}

/// The type its name suggests, like `text/csv`. Not a security check.
pub async fn mime_type(path: &str) -> Result<String> {
    default_disk()?.mime_type(path).await
}

/// Size, time and type in one go.
pub async fn metadata(path: &str) -> Result<Metadata> {
    default_disk()?.metadata(path).await
}

/// Where the file is on this machine, or `None` for disks that aren't local.
pub fn path(path: &str) -> Result<Option<PathBuf>> {
    default_disk()?.path(path)
}

/// Send a file to the browser to be saved. Return it from a handler.
pub fn download(path: &str) -> Result<FileResponse> {
    default_disk()?.download(path)
}

/// Send a file to the browser to be shown. Return it from a handler.
pub fn response(path: &str) -> Result<FileResponse> {
    default_disk()?.response(path)
}

/// The public URL of a file.
pub async fn url(path: &str) -> Result<String> {
    default_disk()?.url(path).await
}

/// A URL that gives access to a private file for a while: `storage::temporary_url("invoices/1.pdf", 5.minutes()).await?`
pub async fn temporary_url(path: &str, expires: impl Lifetime) -> Result<String> {
    default_disk()?.temporary_url(path, expires).await
}

/// A URL a browser can upload one file to for a while.
pub async fn temporary_upload_url(path: &str, expires: impl Lifetime) -> Result<TemporaryUpload> {
    default_disk()?.temporary_upload_url(path, expires).await
}

/// A URL for uploads that declare this `Content-Type`.
pub async fn temporary_upload_url_with_type(path: &str, expires: impl Lifetime, content_type: &str) -> Result<TemporaryUpload> {
    default_disk()?.temporary_upload_url_with_type(path, expires, content_type).await
}

/// Write a file, replacing any old one.
pub async fn put(path: &str, contents: impl Into<Contents>) -> Result<()> {
    default_disk()?.put(path, contents).await
}

/// Write a file with a `Content-Type` of your own.
pub async fn put_with_type(path: &str, contents: impl Into<Contents>, content_type: &str) -> Result<()> {
    default_disk()?.put_with_type(path, contents, content_type).await
}

/// Copy a file.
pub async fn copy(from: &str, to: &str) -> Result<()> {
    default_disk()?.copy(from, to).await
}

/// Move a file.
pub async fn move_to(from: &str, to: &str) -> Result<()> {
    default_disk()?.move_to(from, to).await
}

/// Delete a file. Fine if it isn't there.
pub async fn delete(path: &str) -> Result<()> {
    default_disk()?.delete(path).await
}

/// Delete several files. The error is a [`DeleteFailed`] when some are still there.
pub async fn delete_many<P: AsRef<str>>(paths: impl IntoIterator<Item = P>) -> Result<()> {
    default_disk()?.delete_many(paths).await
}

/// The files in a directory. An empty path is the whole disk.
pub fn files(dir: &str) -> Result<Paths> {
    default_disk()?.files(dir)
}

/// The files in a directory and all its subdirectories.
pub fn all_files(dir: &str) -> Result<Paths> {
    default_disk()?.all_files(dir)
}

/// The subdirectories of a directory.
pub fn directories(dir: &str) -> Result<Paths> {
    default_disk()?.directories(dir)
}

/// The subdirectories of a directory, and theirs.
pub fn all_directories(dir: &str) -> Result<Paths> {
    default_disk()?.all_directories(dir)
}

/// Create a directory and its parents. Fine if it exists.
pub async fn make_directory(dir: &str) -> Result<()> {
    default_disk()?.make_directory(dir).await
}

/// Delete a directory and everything in it.
pub async fn delete_directory(dir: &str) -> Result<()> {
    default_disk()?.delete_directory(dir).await
}

#[cfg(test)]
mod tests;
