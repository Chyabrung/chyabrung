use super::{expires_at, lock_key, not_a_number, now_ms, CacheDriver};
use chyabrung_core::{Error, Result};
use sha2::{Digest, Sha256};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

/// Writing a value never takes this long.
const UNFINISHED: Duration = Duration::from_secs(60);

pub(super) struct FileDriver {
    dir: PathBuf,
    guard: tokio::sync::Mutex<()>,
}

struct Stored {
    value: String,
    expires: Option<i64>,
}

fn io_err(path: &Path, e: std::io::Error) -> Error {
    Error::internal(format!("The file cache couldn't use `{}`: {e}", path.display())).with_source(e)
}

fn encode(value: &str, expires: Option<i64>) -> String {
    format!("{}\n{value}", expires.unwrap_or(0))
}

impl FileDriver {
    pub(super) fn new(dir: PathBuf) -> Self {
        Self { dir, guard: tokio::sync::Mutex::new(()) }
    }

    fn path(&self, key: &str) -> PathBuf {
        let hash = hex::encode(Sha256::digest(key.as_bytes()));
        self.dir.join(&hash[0..2]).join(&hash[2..4]).join(&hash)
    }

    async fn read(&self, path: &Path) -> Result<Option<Stored>> {
        let text = match tokio::fs::read_to_string(path).await {
            Ok(t) => t,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io_err(path, e)),
        };
        let Some((head, value)) = text.split_once('\n') else { return Ok(None) };
        let Ok(stamp) = head.parse::<i64>() else { return Ok(None) };
        let expires = (stamp != 0).then_some(stamp);
        if expires.is_some_and(|e| e <= now_ms()) {
            let _ = tokio::fs::remove_file(path).await;
            return Ok(None);
        }
        Ok(Some(Stored { value: value.to_string(), expires }))
    }

    async fn write(&self, path: &Path, value: &str, expires: Option<i64>) -> Result<()> {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await.map_err(|e| io_err(parent, e))?;
        }
        let tmp = path.with_extension(format!("tmp{}", super::random_token()));
        tokio::fs::write(&tmp, encode(value, expires)).await.map_err(|e| io_err(&tmp, e))?;
        if let Err(e) = tokio::fs::rename(&tmp, path).await {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(io_err(path, e));
        }
        Ok(())
    }

    /// Tells whether it was there. The caller holds the guard.
    async fn remove(&self, path: &Path) -> Result<bool> {
        // Only one can rename a file, but on Windows several can delete it.
        let gone = path.with_extension(format!("tmp{}", super::random_token()));
        match tokio::fs::rename(path, &gone).await {
            Ok(()) => {
                let _ = tokio::fs::remove_file(&gone).await;
                Ok(true)
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            Err(e) => Err(io_err(path, e)),
        }
    }
}

#[async_trait::async_trait]
impl CacheDriver for FileDriver {
    async fn get(&self, key: &str) -> Result<Option<String>> {
        Ok(self.read(&self.path(key)).await?.map(|s| s.value))
    }

    async fn put(&self, key: &str, value: String, ttl: Option<Duration>) -> Result<()> {
        self.write(&self.path(key), &value, expires_at(ttl)).await
    }

    async fn add(&self, key: &str, value: String, ttl: Option<Duration>) -> Result<bool> {
        let _g = self.guard.lock().await;
        let path = self.path(key);
        if self.read(&path).await?.is_some() {
            return Ok(false);
        }
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await.map_err(|e| io_err(parent, e))?;
        }
        // Half a file, left by an app that was stopped while writing it, would
        // take the key forever. A new one is still being written.
        let old = |m: std::fs::Metadata| m.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > UNFINISHED);
        if tokio::fs::metadata(&path).await.is_ok_and(old) && self.read(&path).await?.is_none() {
            let _ = tokio::fs::remove_file(&path).await;
        }
        let mut file = match tokio::fs::OpenOptions::new().write(true).create_new(true).open(&path).await {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => return Ok(false),
            Err(e) => return Err(io_err(&path, e)),
        };
        file.write_all(encode(&value, expires_at(ttl)).as_bytes()).await.map_err(|e| io_err(&path, e))?;
        file.flush().await.map_err(|e| io_err(&path, e))?;
        Ok(true)
    }

    async fn increment(&self, key: &str, by: i64) -> Result<Option<i64>> {
        let _g = self.guard.lock().await;
        let path = self.path(key);
        let Some(stored) = self.read(&path).await? else { return Ok(None) };
        let next = stored.value.trim().parse::<i64>().map_err(|_| not_a_number(key))?.saturating_add(by);
        self.write(&path, &next.to_string(), stored.expires).await?;
        Ok(Some(next))
    }

    async fn touch(&self, key: &str, ttl: Duration) -> Result<bool> {
        let _g = self.guard.lock().await;
        let path = self.path(key);
        match self.read(&path).await? {
            Some(s) => {
                self.write(&path, &s.value, expires_at(Some(ttl))).await?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    async fn forget(&self, key: &str) -> Result<bool> {
        let _g = self.guard.lock().await;
        let path = self.path(key);
        self.remove(&path).await
    }

    async fn flush(&self) -> Result<()> {
        let mut entries = match tokio::fs::read_dir(&self.dir).await {
            Ok(e) => e,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(io_err(&self.dir, e)),
        };
        while let Some(entry) = entries.next_entry().await.map_err(|e| io_err(&self.dir, e))? {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.len() == 2 && name.chars().all(|c| c.is_ascii_hexdigit()) {
                let path = entry.path();
                tokio::fs::remove_dir_all(&path).await.map_err(|e| io_err(&path, e))?;
            }
        }
        Ok(())
    }

    async fn compare_and_swap(&self, key: &str, expected: Option<&str>, value: String, ttl: Option<Duration>) -> Result<bool> {
        let _g = self.guard.lock().await;
        let path = self.path(key);
        let current = self.read(&path).await?;
        if current.as_ref().map(|s| s.value.as_str()) != expected {
            return Ok(false);
        }
        self.write(&path, &value, expires_at(ttl)).await?;
        Ok(true)
    }

    async fn release_lock(&self, name: &str, owner: &str) -> Result<bool> {
        let _g = self.guard.lock().await;
        let path = self.path(&lock_key(name));
        match self.read(&path).await? {
            Some(s) if s.value == owner => self.remove(&path).await,
            _ => Ok(false),
        }
    }

    async fn refresh_lock(&self, name: &str, owner: &str, ttl: Duration) -> Result<bool> {
        let _g = self.guard.lock().await;
        let path = self.path(&lock_key(name));
        match self.read(&path).await? {
            Some(s) if s.value == owner => {
                self.write(&path, &s.value, expires_at(Some(ttl))).await?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    async fn prune(&self) -> Result<()> {
        let mut dirs = vec![self.dir.clone()];
        while let Some(dir) = dirs.pop() {
            let mut entries = match tokio::fs::read_dir(&dir).await {
                Ok(e) => e,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(io_err(&dir, e)),
            };
            while let Some(entry) = entries.next_entry().await.map_err(|e| io_err(&dir, e))? {
                let path = entry.path();
                let is_dir = entry.file_type().await.map(|t| t.is_dir()).unwrap_or(false);
                if is_dir {
                    dirs.push(path);
                } else if path.extension().is_none() {
                    self.read(&path).await?;
                }
            }
        }
        Ok(())
    }
}
