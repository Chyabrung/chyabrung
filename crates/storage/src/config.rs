//! Which disks the app has.

use crate::disk::Disk;
use crate::fake::fake_root;
use crate::local::{LocalDriver, Mount};
use crate::read_through::ReadThroughDriver;
use crate::s3::S3Disk;
use chyabrung_core::config::env_value;
use chyabrung_core::{Error, Result};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, RwLock};

/// The largest temporary upload unless the disk says otherwise.
const MAX_UPLOAD: u64 = 100 * 1024 * 1024;

/// Settings of a disk in a folder on this machine.
///
/// ```
/// # use chyabrung_storage::LocalDisk;
/// LocalDisk::new("storage/app/documents");
/// LocalDisk::new("storage/app/documents").mount("/documents");
/// LocalDisk::new("storage/app/images").mount("/images").public();
/// ```
#[derive(Debug, Clone)]
pub struct LocalDisk {
    root: PathBuf,
    mount: Option<String>,
    public: bool,
    max_upload: u64,
}

impl LocalDisk {
    /// Files in `root`. A relative folder starts from the app's folder.
    /// Without a [`mount`](Self::mount) the files have no URLs.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into(), mount: None, public: false, max_upload: MAX_UPLOAD }
    }

    /// Serve the files at this path, only to those who have a temporary URL.
    pub fn mount(mut self, path: impl Into<String>) -> Self {
        self.mount = Some(path.into());
        self
    }

    /// Let anyone download the files at the [`mount`](Self::mount) path.
    pub fn public(mut self) -> Self {
        self.public = true;
        self
    }

    /// The largest file, in bytes, that can be sent to a
    /// `temporary_upload_url` of this disk (default 100 MiB).
    pub fn max_upload(mut self, bytes: u64) -> Self {
        self.max_upload = bytes;
        self
    }

    fn mounted(&self) -> Option<Mount> {
        let prefix = self.mount.as_deref()?.trim_matches('/');
        Some(Mount { prefix: format!("/{prefix}"), public: self.public, max_upload: self.max_upload })
    }
}

/// Settings of a disk that takes over from another one. Files are read from
/// the primary disk, and from the fallback when they aren't there yet.
/// New files go to the primary disk.
///
/// ```
/// # use chyabrung_storage::ReadThroughDisk;
/// ReadThroughDisk::new("s3", "local");
/// ```
#[derive(Debug, Clone)]
pub struct ReadThroughDisk {
    primary: String,
    fallback: String,
    promote: bool,
    throw: bool,
}

impl ReadThroughDisk {
    /// Read from the disk named `primary`, then from `fallback`. A file
    /// found on the fallback is copied to the primary disk.
    pub fn new(primary: impl Into<String>, fallback: impl Into<String>) -> Self {
        Self { primary: primary.into(), fallback: fallback.into(), promote: true, throw: false }
    }

    /// Don't copy files to the primary disk when they are read.
    pub fn without_promotion(mut self) -> Self {
        self.promote = false;
        self
    }

    /// Fail the read when the copy to the primary disk fails. By default
    /// the read goes on and a warning is logged.
    pub fn throw_on_promotion_failure(mut self) -> Self {
        self.throw = true;
        self
    }
}

/// How a disk is made: a [`LocalDisk`], [`S3Disk`], [`ReadThroughDisk`], or
/// a ready [`Disk`].
#[derive(Debug, Clone)]
#[allow(missing_docs)]
pub enum DiskConfig {
    Local(LocalDisk),
    S3(Box<S3Disk>),
    ReadThrough(ReadThroughDisk),
    Ready(Disk),
}

impl From<LocalDisk> for DiskConfig {
    fn from(d: LocalDisk) -> Self {
        Self::Local(d)
    }
}
impl From<S3Disk> for DiskConfig {
    fn from(d: S3Disk) -> Self {
        Self::S3(Box::new(d))
    }
}
impl From<ReadThroughDisk> for DiskConfig {
    fn from(d: ReadThroughDisk) -> Self {
        Self::ReadThrough(d)
    }
}
impl From<Disk> for DiskConfig {
    fn from(d: Disk) -> Self {
        Self::Ready(d)
    }
}

/// The app's disks, usually kept in `src/config/filesystems.rs`:
///
/// ```
/// use chyabrung_storage::{Filesystems, LocalDisk};
///
/// pub fn filesystems() -> Filesystems {
///     Filesystems::from_env()
///         .add_disk("documents", LocalDisk::new("storage/app/documents"))
/// }
/// ```
///
/// Give it to the app with `App::new().storage(filesystems())`, and call
/// `filesystems().install()` in `main` so background jobs use it too.
#[derive(Clone)]
pub struct Filesystems {
    default: String,
    disks: BTreeMap<String, DiskConfig>,
    built: Arc<RwLock<BTreeMap<String, Disk>>>,
}

impl std::fmt::Debug for Filesystems {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Filesystems").field("default", &self.default).field("disks", &self.disks.keys()).finish()
    }
}

static INSTALLED: RwLock<Option<Filesystems>> = RwLock::new(None);

impl Filesystems {
    /// The built-in disks `local`, `public` and `s3`, with `FILESYSTEM_DISK`
    /// (default `local`) as the default.
    pub fn from_env() -> Self {
        chyabrung_core::config::load_dotenv();
        let disks = [
            ("local", LocalDisk::new("storage/app/private").mount("/private-storage")),
            ("public", LocalDisk::new("storage/app/public").mount("/storage").public()),
        ];
        Self {
            default: env_value("FILESYSTEM_DISK").unwrap_or_else(|| "local".into()),
            disks: disks.into_iter().map(|(n, d)| (n.to_string(), d.into())).collect(),
            built: Arc::default(),
        }
    }

    /// Add a disk, or replace a built-in one.
    pub fn add_disk(mut self, name: &str, disk: impl Into<DiskConfig>) -> Self {
        self.disks.insert(name.to_string(), disk.into());
        self.built = Arc::default();
        self
    }

    /// Use the disk `name` when none is named.
    pub fn with_default(mut self, name: &str) -> Self {
        self.default = name.to_string();
        self
    }

    /// Use these disks everywhere a request doesn't bring its own
    /// (background jobs, scripts).
    pub fn install(self) {
        *INSTALLED.write().unwrap_or_else(|e| e.into_inner()) = Some(self);
    }

    /// The disks in use: those of the app handling the current request,
    /// else the [installed](Filesystems::install) ones, else
    /// [`Filesystems::from_env`].
    pub fn current() -> Self {
        static FROM_ENV: OnceLock<Filesystems> = OnceLock::new();
        chyabrung_core::extract::current_state::<Filesystems>()
            .or_else(|| INSTALLED.read().unwrap_or_else(|e| e.into_inner()).clone())
            .unwrap_or_else(|| FROM_ENV.get_or_init(Filesystems::from_env).clone())
    }

    /// The default disk.
    pub fn default_disk(&self) -> Result<Disk> {
        self.disk(&self.default)
    }

    /// The disk named `name`.
    pub fn disk(&self, name: &str) -> Result<Disk> {
        self.named(name, 0)
    }

    fn named(&self, name: &str, depth: usize) -> Result<Disk> {
        if let Some(root) = fake_root(name) {
            return Ok(self.fake(name, root));
        }
        if let Some(d) = self.built.read().unwrap_or_else(|e| e.into_inner()).get(name) {
            return Ok(d.clone());
        }
        let config = match self.disks.get(name) {
            Some(c) => c.clone(),
            None if name == "s3" => S3Disk::from_env()?.into(),
            None => {
                let mut names: Vec<&str> = self.disks.keys().map(String::as_str).collect();
                names.push("s3");
                return Err(Error::internal(format!(
                    "There is no disk named `{name}`. Use one of {}, or add it with `Filesystems::add_disk`",
                    names.join(", ")
                )));
            }
        };
        let read_through = matches!(config, DiskConfig::ReadThrough(_));
        let disk = self.make(name, config, depth)?;
        // A read-through disk made in a test may hold a fake.
        if !(read_through && chyabrung_core::test_run::TestRun::current().is_some()) {
            self.built.write().unwrap_or_else(|e| e.into_inner()).insert(name.to_string(), disk.clone());
        }
        Ok(disk)
    }

    fn make(&self, name: &str, config: DiskConfig, depth: usize) -> Result<Disk> {
        if depth > 4 {
            return Err(Error::internal(format!("The read-through disk `{name}` reads through itself")));
        }
        Ok(match config {
            DiskConfig::Local(d) => Disk::custom(LocalDriver { name: name.into(), mount: d.mounted(), root: d.root }),
            DiskConfig::S3(d) => Disk::custom(d.driver()?),
            DiskConfig::ReadThrough(d) => Disk::custom(ReadThroughDriver {
                primary: self.named(&d.primary, depth + 1)?.driver,
                fallback: self.named(&d.fallback, depth + 1)?.driver,
                promote: d.promote,
                throw_on_promotion_failure: d.throw,
                locks: Default::default(),
            }),
            DiskConfig::Ready(d) => d,
        })
    }

    /// The disk made from settings given on the spot. A local one has no URLs.
    pub(crate) fn build(&self, config: DiskConfig) -> Result<Disk> {
        let config = match config {
            DiskConfig::Local(d) => LocalDisk::new(d.root).into(),
            other => other,
        };
        self.make("on-demand", config, 0)
    }

    fn fake(&self, name: &str, root: PathBuf) -> Disk {
        let mount = match self.disks.get(name) {
            Some(DiskConfig::Local(d)) => d.mounted(),
            _ => Some(Mount { prefix: format!("/{name}"), public: true, max_upload: MAX_UPLOAD }),
        };
        Disk::custom(LocalDriver { name: name.into(), root, mount })
    }

    /// Name and path of each disk served over HTTP.
    pub(crate) fn mounts(&self) -> Vec<(String, Mount)> {
        self.disks
            .iter()
            .filter_map(|(name, d)| match d {
                DiskConfig::Local(d) => Some((name.clone(), d.mounted()?)),
                _ => None,
            })
            .collect()
    }
}
