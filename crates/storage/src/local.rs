//! Files in a folder on this machine.

use crate::driver::{guess_type, invalid_path, join, not_found, ByteStream, Driver, FileOptions, FileStream, Metadata, Paths, TemporaryUpload};
use crate::signing::Grant;
use crate::sigv4::encode_path;
use bytes::Bytes;
use chyabrung_core::{Error, Result};
use futures_util::stream;
use chyabrung_core::static_files::{forget_resized, has_resized};
use std::collections::{BTreeMap, HashMap};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

/// Files being written have this prefix until they are complete.
const PARTIAL: &str = ".chy-partial-";
/// A partial file nobody wrote to for this long was left by an app that stopped.
const ABANDONED: Duration = Duration::from_secs(24 * 60 * 60);
/// How often a folder is searched for them.
const SWEEP_EVERY: Duration = Duration::from_secs(60 * 60);

/// Where a local disk is served over HTTP.
#[derive(Debug, Clone)]
pub(crate) struct Mount {
    pub prefix: String,
    /// Anyone may download files, without a signed URL.
    pub public: bool,
    /// The largest file a temporary upload URL takes.
    pub max_upload: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct LocalDriver {
    pub name: String,
    pub root: PathBuf,
    pub mount: Option<Mount>,
}

/// Deletes the partial file unless the write finished.
struct Partial(Option<PathBuf>);

impl Drop for Partial {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Delete partial files that are older than `age`.
fn sweep(dir: &Path, age: Duration) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let old = || Some(SystemTime::now().duration_since(entry.metadata().ok()?.modified().ok()?).ok()? >= age);
        if entry.file_name().to_string_lossy().starts_with(PARTIAL) && old() == Some(true) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Sweep a folder that is written to, now and then, in the background.
fn sweep_sometimes(dir: &Path) {
    static DONE: OnceLock<Mutex<HashMap<PathBuf, Instant>>> = OnceLock::new();
    let mut done = DONE.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner());
    if done.get(dir).is_some_and(|at| at.elapsed() < SWEEP_EVERY) {
        return;
    }
    if done.len() >= 1000 {
        done.clear();
    }
    done.insert(dir.to_path_buf(), Instant::now());
    let dir = dir.to_path_buf();
    tokio::task::spawn_blocking(move || sweep(&dir, ABANDONED));
}

/// Forget the smaller versions of a picture that is gone or has changed.
async fn forget(path: PathBuf) {
    let _ = tokio::task::spawn_blocking(move || forget_resized(&path)).await;
}

fn is_missing(e: &std::io::Error) -> bool {
    // 20 is ENOTDIR: a parent of the path is a file.
    e.kind() == ErrorKind::NotFound || (cfg!(unix) && e.raw_os_error() == Some(20))
}

impl LocalDriver {
    /// The real path, refusing symbolic links that lead outside the root.
    async fn resolve(&self, path: &str) -> Result<PathBuf> {
        let full = self.full(path);
        let Ok(root) = tokio::fs::canonicalize(&self.root).await else { return Ok(full) };
        let mut cur = full.clone();
        loop {
            match tokio::fs::canonicalize(&cur).await {
                Ok(real) if real.starts_with(&root) => return Ok(full),
                Ok(_) => return Err(invalid_path(path)),
                // Exists but leads nowhere: a dangling link.
                Err(e) if e.kind() == ErrorKind::NotFound && tokio::fs::symlink_metadata(&cur).await.is_ok() => {
                    return Err(invalid_path(path))
                }
                Err(_) => {
                    if !cur.pop() {
                        return Err(invalid_path(path));
                    }
                }
            }
        }
    }

    fn full(&self, path: &str) -> PathBuf {
        path.split('/').filter(|s| !s.is_empty()).fold(self.root.clone(), |p, s| p.join(s))
    }

    fn mounted(&self, path: &str) -> Result<(String, &Mount)> {
        let mount = self.mount.as_ref().ok_or_else(|| {
            Error::internal(format!(
                "The disk `{}` has no URLs. Give it a path to be served at: `LocalDisk::new(..).mount(\"/files\")`",
                self.name
            ))
        })?;
        let app = chyabrung_core::config::env_value("APP_URL").unwrap_or_default();
        Ok((format!("{}{}/{}", app.trim_end_matches('/'), mount.prefix, encode_path(path)), mount))
    }

    /// An open file and what it is.
    async fn open(&self, path: &str) -> Result<(tokio::fs::File, Metadata)> {
        let missing = |e: std::io::Error| if is_missing(&e) { not_found(path) } else { e.into() };
        // On Windows, opening a folder is an error of its own.
        self.metadata(path).await?;
        let file = tokio::fs::File::open(self.full(path)).await.map_err(missing)?;
        // Asked again, because the file may just have been replaced.
        let meta = file.metadata().await?;
        Ok((file, Metadata { size: meta.len(), last_modified: meta.modified()?.into(), content_type: guess_type(path) }))
    }

    async fn walk(self, dir: String, nested: bool, want_dirs: bool) -> Result<Vec<String>> {
        let mut found = Vec::new();
        let mut pending = vec![dir];
        while let Some(dir) = pending.pop() {
            let mut entries = match tokio::fs::read_dir(self.resolve(&dir).await?).await {
                Ok(r) => r,
                Err(e) if is_missing(&e) => continue,
                Err(e) => return Err(e.into()),
            };
            while let Some(entry) = entries.next_entry().await? {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with(PARTIAL) {
                    continue;
                }
                let path = join(&dir, &name);
                let kind = entry.file_type().await?;
                if kind.is_dir() {
                    if want_dirs {
                        found.push(path.clone());
                    }
                    if nested {
                        pending.push(path);
                    }
                } else if !want_dirs && (kind.is_file() || self.metadata(&path).await.is_ok()) {
                    found.push(path);
                }
            }
        }
        found.sort();
        Ok(found)
    }

    /// Fill a partial file next to the target, then move it into place, so
    /// readers never see half a file.
    async fn store(&self, path: &str, mut data: ByteStream) -> Result<()> {
        let target = self.resolve(path).await?;
        let dir = target.parent().unwrap_or(&self.root);
        tokio::fs::create_dir_all(dir).await?;
        sweep_sometimes(dir);
        let temp = dir.join(format!("{PARTIAL}{}", uuid::Uuid::new_v4().simple()));
        let mut partial = Partial(Some(temp.clone()));
        let mut file = tokio::fs::File::create(&temp).await?;
        while let Some(chunk) = data.try_next().await? {
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        drop(file.into_std().await);
        replace(&temp, &target).await?;
        partial.0 = None;
        forget(target).await;
        Ok(())
    }
}

/// Rename, waiting a moment when Windows says another program (often a
/// virus scanner) has the file open.
async fn replace(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match tokio::fs::rename(from, to).await {
            Err(e) if cfg!(windows) && e.kind() == ErrorKind::PermissionDenied && tries < 10 && !to.is_dir() => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(5 * tries)).await;
            }
            done => return done,
        }
    }
}

fn chunks(file: tokio::fs::File) -> ByteStream {
    ByteStream::new(stream::try_unfold(file, |mut file| async move {
        let mut buf = vec![0u8; 64 * 1024];
        let n = file.read(&mut buf).await?;
        buf.truncate(n);
        Ok::<_, std::io::Error>((n > 0).then(|| (Bytes::from(buf), file)))
    }))
}

#[async_trait::async_trait]
impl Driver for LocalDriver {
    async fn read(&self, path: &str) -> Result<FileStream> {
        let (file, metadata) = self.open(path).await?;
        Ok(FileStream { stream: chunks(file), metadata })
    }

    async fn read_range(&self, path: &str, first: u64, last: u64) -> Result<ByteStream> {
        let (mut file, _) = self.open(path).await?;
        file.seek(std::io::SeekFrom::Start(first)).await?;
        Ok(chunks(file).part(0, last.saturating_sub(first)))
    }

    async fn write(&self, path: &str, data: Bytes, _content_type: &str) -> Result<()> {
        self.store(path, ByteStream::new(stream::iter([Ok::<_, Error>(data)]))).await
    }

    async fn write_stream(&self, path: &str, data: ByteStream, _content_type: &str) -> Result<()> {
        self.store(path, data).await
    }

    async fn metadata(&self, path: &str) -> Result<Metadata> {
        let meta = match tokio::fs::metadata(self.resolve(path).await?).await {
            Ok(m) if m.is_file() => m,
            Ok(_) => return Err(not_found(path)),
            Err(e) if is_missing(&e) => return Err(not_found(path)),
            Err(e) => return Err(e.into()),
        };
        Ok(Metadata { size: meta.len(), last_modified: meta.modified()?.into(), content_type: guess_type(path) })
    }

    async fn delete(&self, path: &str) -> Result<()> {
        match tokio::fs::remove_file(self.resolve(path).await?).await {
            Err(e) if !is_missing(&e) => Err(e.into()),
            _ => {
                forget(self.full(path)).await;
                Ok(())
            }
        }
    }

    fn files(&self, dir: &str, nested: bool) -> Paths {
        Paths::once(self.clone().walk(dir.to_string(), nested, false))
    }

    fn directories(&self, dir: &str, nested: bool) -> Paths {
        Paths::once(self.clone().walk(dir.to_string(), nested, true))
    }

    async fn make_directory(&self, dir: &str) -> Result<()> {
        Ok(tokio::fs::create_dir_all(self.resolve(dir).await?).await?)
    }

    async fn delete_directory(&self, dir: &str) -> Result<()> {
        let folder = self.resolve(dir).await?;
        let files = if has_resized() { self.clone().walk(dir.to_string(), true, false).await.unwrap_or_default() } else { Vec::new() };
        match tokio::fs::remove_dir_all(folder).await {
            Err(e) if !is_missing(&e) => return Err(e.into()),
            _ => {}
        }
        for file in files {
            forget(self.full(&file)).await;
        }
        Ok(())
    }

    async fn move_to(&self, from: &str, to: &str) -> Result<()> {
        self.metadata(from).await?;
        let (source, target) = (self.resolve(from).await?, self.resolve(to).await?);
        if let Some(dir) = target.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        replace(&source, &target).await?;
        forget(source).await;
        forget(target).await;
        Ok(())
    }

    async fn url(&self, path: &str) -> Result<String> {
        match self.mounted(path)? {
            (url, Mount { public: true, .. }) => Ok(url),
            _ => Err(Error::internal(format!(
                "Files on the disk `{}` are private. Use `temporary_url`, or make the disk public with `.public()`",
                self.name
            ))),
        }
    }

    async fn temporary_url(&self, path: &str, expires: Duration, options: &FileOptions) -> Result<String> {
        let (url, _) = self.mounted(path)?;
        let grant = Grant { disk: &self.name, method: "GET", path, options: options.clone() };
        Ok(format!("{url}?{}", grant.query(expires)?))
    }

    async fn temporary_upload_url(&self, path: &str, expires: Duration, content_type: Option<&str>) -> Result<TemporaryUpload> {
        let (url, _) = self.mounted(path)?;
        let options = FileOptions { disposition: None, content_type: content_type.map(str::to_owned) };
        let query = Grant { disk: &self.name, method: "PUT", path, options }.query(expires)?;
        let headers: BTreeMap<_, _> = content_type.map(|t| ("content-type".to_string(), t.to_string())).into_iter().collect();
        Ok(TemporaryUpload { url: format!("{url}?{query}"), method: "PUT".into(), headers })
    }

    fn path(&self, path: &str) -> Option<PathBuf> {
        Some(self.full(path))
    }

    fn places(&self, path: &str) -> Vec<String> {
        let full = self.full(path);
        let real = std::fs::canonicalize(&full).or_else(|_| std::path::absolute(&full)).unwrap_or(full);
        vec![format!("file:{}", real.display())]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abandoned_partial_files_are_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let partial = dir.path().join(format!("{PARTIAL}1"));
        std::fs::write(&partial, "half").unwrap();
        std::fs::write(dir.path().join("whole.txt"), "x").unwrap();
        sweep(dir.path(), ABANDONED);
        assert!(partial.exists(), "it may still be written");
        sweep(dir.path(), Duration::ZERO);
        assert!(!partial.exists() && dir.path().join("whole.txt").exists());
    }
}
