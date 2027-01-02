//! A disk that moves files over from another one as they are read.

use crate::driver::{ByteStream, DeleteFailed, Driver, FileOptions, FileStream, Metadata, NotFound, Paths, TemporaryUpload};
use bytes::Bytes;
use chyabrung_core::Result;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::sync::RwLock;

/// Keeps a copy of an old file from replacing a newer one. Writing a path
/// takes its lock shared, copying it over from the fallback takes it alone.
#[derive(Default)]
pub(crate) struct Locks(Mutex<HashMap<String, Weak<RwLock<()>>>>);

impl Locks {
    fn of(&self, path: &str) -> Arc<RwLock<()>> {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(lock) = map.get(path).and_then(Weak::upgrade) {
            return lock;
        }
        if map.len() >= 256 {
            map.retain(|_, lock| lock.strong_count() > 0);
        }
        let lock = Arc::default();
        map.insert(path.to_string(), Arc::downgrade(&lock));
        lock
    }

    /// Wait for the copies that are being made of these paths.
    async fn settled(&self, is_meant: impl Fn(&str) -> bool) {
        let busy: Vec<_> = {
            let map = self.0.lock().unwrap_or_else(|e| e.into_inner());
            map.iter().filter(|(path, _)| is_meant(path)).filter_map(|(_, lock)| lock.upgrade()).collect()
        };
        for lock in busy {
            drop(lock.read().await);
        }
    }
}

pub(crate) struct ReadThroughDriver {
    pub primary: Arc<dyn Driver>,
    pub fallback: Arc<dyn Driver>,
    pub promote: bool,
    pub throw_on_promotion_failure: bool,
    pub locks: Locks,
}

impl ReadThroughDriver {
    /// The disk that has the file; the primary one if neither does.
    async fn holder(&self, path: &str) -> Result<&Arc<dyn Driver>> {
        for disk in [&self.primary, &self.fallback] {
            match disk.metadata(path).await {
                Ok(_) => return Ok(disk),
                Err(e) if e.is::<NotFound>() => {}
                Err(e) => return Err(e),
            }
        }
        Ok(&self.primary)
    }

    async fn promoted(&self, path: &str) -> Result<FileStream> {
        let lock = self.locks.of(path);
        // Someone else writes or copies this file: leave it to them.
        let Ok(_alone) = lock.try_write() else { return self.fallback.read(path).await };
        match self.primary.read(path).await {
            Err(e) if e.is::<NotFound>() => {}
            done => return done,
        }
        let file = self.fallback.read(path).await?;
        self.primary.write_stream(path, file.stream, &file.metadata.content_type).await?;
        self.primary.read(path).await
    }

    fn both(&self, list: impl Fn(&dyn Driver) -> Paths) -> Paths {
        let (a, b) = (list(&*self.primary), list(&*self.fallback));
        Paths::once(async move {
            let mut all: BTreeSet<String> = a.try_collect().await?;
            all.extend(b.try_collect::<Vec<_>>().await?);
            Ok(all.into_iter().collect())
        })
    }
}

#[async_trait::async_trait]
impl Driver for ReadThroughDriver {
    async fn read(&self, path: &str) -> Result<FileStream> {
        match self.primary.read(path).await {
            Err(e) if e.is::<NotFound>() => {}
            done => return done,
        }
        if !self.promote {
            return self.fallback.read(path).await;
        }
        match self.promoted(path).await {
            Err(e) if !e.is::<NotFound>() && !self.throw_on_promotion_failure => {
                tracing::warn!(path, "could not copy the file to the primary disk: {}", e.message());
                self.fallback.read(path).await
            }
            done => done,
        }
    }

    async fn read_range(&self, path: &str, first: u64, last: u64) -> Result<ByteStream> {
        match self.primary.read_range(path, first, last).await {
            Err(e) if e.is::<NotFound>() => self.fallback.read_range(path, first, last).await,
            done => done,
        }
    }

    async fn write(&self, path: &str, data: Bytes, content_type: &str) -> Result<()> {
        let lock = self.locks.of(path);
        let _writing = lock.read().await;
        self.primary.write(path, data, content_type).await
    }

    async fn write_stream(&self, path: &str, data: ByteStream, content_type: &str) -> Result<()> {
        let lock = self.locks.of(path);
        let _writing = lock.read().await;
        self.primary.write_stream(path, data, content_type).await
    }

    async fn metadata(&self, path: &str) -> Result<Metadata> {
        match self.primary.metadata(path).await {
            Err(e) if e.is::<NotFound>() => self.fallback.metadata(path).await,
            done => done,
        }
    }

    async fn delete(&self, path: &str) -> Result<()> {
        // The fallback goes first: if that fails, the newer copy is still there.
        self.fallback.delete(path).await?;
        // Nothing can be copied from it any more, but a copy may be on its way.
        self.locks.settled(|p| p == path).await;
        self.primary.delete(path).await
    }

    async fn delete_many(&self, paths: &[String]) -> Result<()> {
        let mut failures = Vec::new();
        for (disk, last) in [(&self.fallback, false), (&self.primary, true)] {
            if last {
                self.locks.settled(|p| paths.iter().any(|q| p == q)).await;
            }
            if let Err(e) = disk.delete_many(paths).await {
                match DeleteFailed::into_failures(&e) {
                    Some(f) => failures.extend(f),
                    None => return Err(e),
                }
            }
        }
        let mut seen = BTreeSet::new();
        failures.retain(|(p, _)| seen.insert(p.clone()));
        DeleteFailed::check(failures)
    }

    fn files(&self, dir: &str, nested: bool) -> Paths {
        self.both(|d| d.files(dir, nested))
    }

    fn directories(&self, dir: &str, nested: bool) -> Paths {
        self.both(|d| d.directories(dir, nested))
    }

    async fn make_directory(&self, dir: &str) -> Result<()> {
        self.primary.make_directory(dir).await
    }

    async fn delete_directory(&self, dir: &str) -> Result<()> {
        self.fallback.delete_directory(dir).await?;
        self.locks.settled(|p| p.strip_prefix(dir).is_some_and(|rest| rest.starts_with('/'))).await;
        self.primary.delete_directory(dir).await
    }

    async fn copy(&self, from: &str, to: &str) -> Result<()> {
        let lock = self.locks.of(to);
        let _writing = lock.read().await;
        match self.primary.copy(from, to).await {
            Err(e) if e.is::<NotFound>() => {
                let file = self.fallback.read(from).await?;
                self.primary.write_stream(to, file.stream, &file.metadata.content_type).await
            }
            done => done,
        }
    }

    async fn url(&self, path: &str) -> Result<String> {
        self.holder(path).await?.url(path).await
    }

    async fn temporary_url(&self, path: &str, expires: Duration, options: &FileOptions) -> Result<String> {
        self.holder(path).await?.temporary_url(path, expires, options).await
    }

    async fn temporary_upload_url(&self, path: &str, expires: Duration, content_type: Option<&str>) -> Result<TemporaryUpload> {
        self.primary.temporary_upload_url(path, expires, content_type).await
    }

    fn path(&self, path: &str) -> Option<PathBuf> {
        self.primary.path(path)
    }

    fn places(&self, path: &str) -> Vec<String> {
        [self.primary.places(path), self.fallback.places(path)].concat()
    }

    fn s3_bucket(&self) -> Option<crate::S3Bucket> {
        self.primary.s3_bucket()
    }
}
