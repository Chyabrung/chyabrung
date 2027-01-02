//! [`Disk`]: files in one place.

use crate::driver::{
    dir_path, file_path, guess_type, invalid_path, ByteStream, Driver, FileOptions, FileStream, Metadata, NotFound, Paths, TemporaryUpload,
    TooLarge,
};
use crate::response::FileResponse;
use crate::s3::S3Bucket;
use bytes::{Bytes, BytesMut};
use chyabrung_core::duration::Lifetime;
use chyabrung_core::time::Timestamp;
use chyabrung_core::{Error, Result};
use futures_util::Stream;
use serde::de::DeserializeOwned;
use std::path::PathBuf;
use std::sync::Arc;

/// The most [`Disk::get`] reads into memory: 8 MiB.
pub const MAX_IN_MEMORY: u64 = 8 * 1024 * 1024;

/// What a file can be written from: text or bytes, owned or borrowed.
#[derive(Debug, Clone)]
pub struct Contents(pub Bytes);

macro_rules! contents {
    ($($t:ty => |$v:ident| $e:expr),* $(,)?) => {$(
        impl From<$t> for Contents {
            fn from($v: $t) -> Self {
                Contents($e)
            }
        }
    )*};
}

contents! {
    Bytes => |v| v,
    &Bytes => |v| v.clone(),
    Vec<u8> => |v| v.into(),
    &Vec<u8> => |v| Bytes::copy_from_slice(v),
    &[u8] => |v| Bytes::copy_from_slice(v),
    String => |v| v.into(),
    &String => |v| Bytes::copy_from_slice(v.as_bytes()),
    &str => |v| Bytes::copy_from_slice(v.as_bytes()),
}
impl<const N: usize> From<&[u8; N]> for Contents {
    fn from(v: &[u8; N]) -> Self {
        Contents(Bytes::copy_from_slice(v))
    }
}

/// A place files are kept: a folder or a bucket. Get one with
/// [`storage::disk`](crate::disk); the functions of this module do the same
/// on the default disk. Cheap to clone.
#[derive(Clone)]
pub struct Disk {
    pub(crate) driver: Arc<dyn Driver>,
}

impl std::fmt::Debug for Disk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Disk")
    }
}

impl Disk {
    /// A disk that keeps files with your own [`Driver`].
    pub fn custom(driver: impl Driver) -> Self {
        Self { driver: Arc::new(driver) }
    }

    /// Whether both are the same file.
    fn same_file(&self, from: &str, other: &Disk, to: &str) -> bool {
        let places = self.driver.places(from);
        (from == to && Arc::ptr_eq(&self.driver, &other.driver)) || (!places.is_empty() && places == other.driver.places(to))
    }

    /// Whether deleting `from` here would also delete `to` there.
    fn shares_file(&self, from: &str, other: &Disk, to: &str) -> bool {
        let places = other.driver.places(to);
        self.driver.places(from).iter().any(|p| places.contains(p))
    }

    // ---- reading ---------------------------------------------------------

    /// The contents of a file of up to 8 MiB.
    pub async fn get(&self, path: &str) -> Result<Bytes> {
        self.get_with_limit(path, MAX_IN_MEMORY).await
    }

    /// The contents of a file of up to `limit` bytes. A larger one is a
    /// [`TooLarge`] error.
    pub async fn get_with_limit(&self, path: &str, limit: u64) -> Result<Bytes> {
        let mut file = self.read_stream(path).await?;
        let too_large = || Error::from(TooLarge { path: path.to_string(), limit });
        if file.metadata.size > limit {
            return Err(too_large());
        }
        let mut all = BytesMut::new();
        while let Some(chunk) = file.stream.try_next().await? {
            if (all.len() + chunk.len()) as u64 > limit {
                return Err(too_large());
            }
            all.extend_from_slice(&chunk);
        }
        Ok(all.freeze())
    }

    /// The contents of a text file.
    pub async fn get_string(&self, path: &str) -> Result<String> {
        let bytes = self.get(path).await?;
        String::from_utf8(bytes.into()).map_err(|_| Error::internal(format!("`{path}` is not a text file (UTF-8)")))
    }

    /// Read a JSON file into any type that implements `Deserialize`.
    pub async fn json<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let bytes = self.get(path).await?;
        serde_json::from_slice(&bytes).map_err(|e| Error::internal(format!("The JSON in `{path}` doesn't fit the type you asked for: {e}")))
    }

    /// Read a file in chunks, for files too large for memory.
    pub async fn read_stream(&self, path: &str) -> Result<FileStream> {
        self.driver.read(file_path(path)?).await
    }

    /// Whether the file is there.
    pub async fn exists(&self, path: &str) -> Result<bool> {
        match self.metadata(path).await {
            Ok(_) => Ok(true),
            Err(e) if e.is::<NotFound>() => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Whether the file is not there.
    pub async fn missing(&self, path: &str) -> Result<bool> {
        Ok(!self.exists(path).await?)
    }

    /// The size in bytes.
    pub async fn size(&self, path: &str) -> Result<u64> {
        Ok(self.metadata(path).await?.size)
    }

    /// When the file was last written.
    pub async fn last_modified(&self, path: &str) -> Result<Timestamp> {
        Ok(self.metadata(path).await?.last_modified)
    }

    /// The type its name suggests, like `text/csv`. Not a security check.
    pub async fn mime_type(&self, path: &str) -> Result<String> {
        Ok(self.metadata(path).await?.content_type)
    }

    /// Size, time and type in one go.
    pub async fn metadata(&self, path: &str) -> Result<Metadata> {
        self.driver.metadata(file_path(path)?).await
    }

    /// Where the file is on this machine, or `None` for disks that aren't
    /// local. An empty path gives the disk's root. The file doesn't have to
    /// exist.
    pub fn path(&self, path: &str) -> Result<Option<PathBuf>> {
        Ok(self.driver.path(dir_path(path)?))
    }

    // ---- serving ---------------------------------------------------------

    /// Send the file to the browser to be saved. Return it from a handler.
    pub fn download(&self, path: &str) -> Result<FileResponse> {
        Ok(FileResponse::new(self.clone(), file_path(path)?, false))
    }

    /// Send the file to the browser to be shown. Return it from a handler.
    pub fn response(&self, path: &str) -> Result<FileResponse> {
        Ok(FileResponse::new(self.clone(), file_path(path)?, true))
    }

    /// The public URL of a file. A private local disk has none and returns
    /// an error.
    pub async fn url(&self, path: &str) -> Result<String> {
        self.driver.url(file_path(path)?).await
    }

    /// A URL that gives access to a private file for a while.
    pub async fn temporary_url(&self, path: &str, expires: impl Lifetime) -> Result<String> {
        self.driver.temporary_url(file_path(path)?, expires.time_left(), &FileOptions::default()).await
    }

    /// A URL a browser can upload one file to for a while.
    pub async fn temporary_upload_url(&self, path: &str, expires: impl Lifetime) -> Result<TemporaryUpload> {
        self.driver.temporary_upload_url(file_path(path)?, expires.time_left(), None).await
    }

    /// Like [`temporary_upload_url`](Self::temporary_upload_url), for uploads
    /// that declare this `Content-Type`. The file itself may still be
    /// something else.
    pub async fn temporary_upload_url_with_type(&self, path: &str, expires: impl Lifetime, content_type: &str) -> Result<TemporaryUpload> {
        self.driver.temporary_upload_url(file_path(path)?, expires.time_left(), Some(content_type)).await
    }

    // ---- writing ---------------------------------------------------------

    /// Write a file, replacing any old one.
    pub async fn put(&self, path: &str, contents: impl Into<Contents>) -> Result<()> {
        self.put_with_type(path, contents, &guess_type(path)).await
    }

    /// Write a file with a `Content-Type` of your own. Local disks don't
    /// keep it: there the name decides.
    pub async fn put_with_type(&self, path: &str, contents: impl Into<Contents>, content_type: &str) -> Result<()> {
        self.driver.write(file_path(path)?, contents.into().0, content_type).await
    }

    /// Write a file from a stream of chunks, for files too large for
    /// memory. When the stream fails, the old file (if any) stays.
    pub async fn write_stream<S, E>(&self, path: &str, stream: S) -> Result<()>
    where
        S: Stream<Item = std::result::Result<Bytes, E>> + Send + 'static,
        E: Into<Error>,
    {
        self.driver.write_stream(file_path(path)?, ByteStream::new(stream), &guess_type(path)).await
    }

    /// Copy a file on this disk.
    pub async fn copy(&self, from: &str, to: &str) -> Result<()> {
        self.copy_to_disk_as(self, from, to).await
    }

    /// Move a file on this disk.
    pub async fn move_to(&self, from: &str, to: &str) -> Result<()> {
        self.move_to_disk_as(self, from, to).await
    }

    /// Copy a file to the same path on another disk.
    pub async fn copy_to_disk(&self, disk: &Disk, path: &str) -> Result<()> {
        self.copy_to_disk_as(disk, path, path).await
    }

    /// Copy a file to another disk, under another path.
    pub async fn copy_to_disk_as(&self, disk: &Disk, from: &str, to: &str) -> Result<()> {
        let (from, to) = (file_path(from)?, file_path(to)?);
        if self.same_file(from, disk, to) {
            return self.metadata(from).await.map(|_| ());
        }
        if Arc::ptr_eq(&self.driver, &disk.driver) {
            return self.driver.copy(from, to).await;
        }
        let file = self.driver.read(from).await?;
        disk.driver.write_stream(to, file.stream, &file.metadata.content_type).await
    }

    /// Move a file to the same path on another disk.
    pub async fn move_to_disk(&self, disk: &Disk, path: &str) -> Result<()> {
        self.move_to_disk_as(disk, path, path).await
    }

    /// Move a file to another disk, under another path. The original is
    /// deleted once the copy is complete.
    pub async fn move_to_disk_as(&self, disk: &Disk, from: &str, to: &str) -> Result<()> {
        let (from, to) = (file_path(from)?, file_path(to)?);
        if self.same_file(from, disk, to) {
            return self.metadata(from).await.map(|_| ());
        }
        if Arc::ptr_eq(&self.driver, &disk.driver) {
            return self.driver.move_to(from, to).await;
        }
        self.copy_to_disk_as(disk, from, to).await?;
        // A read-through disk and one of its own two disks.
        if self.shares_file(from, disk, to) {
            return Ok(());
        }
        self.driver.delete(from).await
    }

    // ---- deleting --------------------------------------------------------

    /// Delete a file. Fine if it isn't there.
    pub async fn delete(&self, path: &str) -> Result<()> {
        self.driver.delete(file_path(path)?).await
    }

    /// Delete several files. When some can't be deleted, the others still
    /// are, and the error is a [`DeleteFailed`](crate::DeleteFailed).
    pub async fn delete_many<P: AsRef<str>>(&self, paths: impl IntoIterator<Item = P>) -> Result<()> {
        let paths = paths.into_iter().map(|p| file_path(p.as_ref()).map(str::to_owned)).collect::<Result<Vec<_>>>()?;
        self.driver.delete_many(&paths).await
    }

    // ---- directories -----------------------------------------------------

    /// The files in a directory. An empty path is the whole disk.
    pub fn files(&self, dir: &str) -> Result<Paths> {
        Ok(self.driver.files(dir_path(dir)?, false))
    }

    /// The files in a directory and all its subdirectories.
    pub fn all_files(&self, dir: &str) -> Result<Paths> {
        Ok(self.driver.files(dir_path(dir)?, true))
    }

    /// The subdirectories of a directory.
    pub fn directories(&self, dir: &str) -> Result<Paths> {
        Ok(self.driver.directories(dir_path(dir)?, false))
    }

    /// The subdirectories of a directory, and theirs.
    pub fn all_directories(&self, dir: &str) -> Result<Paths> {
        Ok(self.driver.directories(dir_path(dir)?, true))
    }

    /// Create a directory and its parents. Fine if it exists.
    pub async fn make_directory(&self, dir: &str) -> Result<()> {
        self.driver.make_directory(dir_path(dir)?).await
    }

    /// Delete a directory and everything in it. The disk's root can't be
    /// deleted.
    pub async fn delete_directory(&self, dir: &str) -> Result<()> {
        match dir_path(dir)? {
            "" => Err(invalid_path(dir)),
            dir => self.driver.delete_directory(dir).await,
        }
    }

    /// The S3 bucket behind this disk, for requests a disk has no method
    /// for. An error on other disks.
    pub fn s3_bucket(&self) -> Result<S3Bucket> {
        self.driver.s3_bucket().ok_or_else(|| Error::internal("This disk is not in an S3 bucket"))
    }
}
