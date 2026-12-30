//! Disks for tests.

use crate::config::Filesystems;
use crate::disk::{Contents, Disk};
use chyabrung_core::test_run::TestRun;
use chyabrung_core::{Error, Result};
use std::collections::HashMap;
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// The current test's fake disks. The folders go away with the test.
#[derive(Default)]
struct Fakes(Mutex<HashMap<String, tempfile::TempDir>>);

pub(crate) fn fake_root(name: &str) -> Option<PathBuf> {
    let fakes = TestRun::current()?.get::<Fakes>()?;
    let map = fakes.0.lock().unwrap_or_else(|e| e.into_inner());
    map.get(name).map(|d| d.path().to_path_buf())
}

/// Replace the disk `name` with an empty temporary folder for the rest of
/// the current test. Works for any disk, `s3` too; other tests are not
/// affected.
///
/// ```ignore
/// #[chyabrung::test]
/// async fn saves_the_report() {
///     let disk = storage::fake("s3").unwrap();
///     save_report().await.unwrap();
///     disk.assert_exists("reports/may.csv").await;
/// }
/// ```
pub fn fake(name: &str) -> Result<FakeDisk> {
    let test = TestRun::current().ok_or_else(|| Error::internal("`storage::fake` is for tests: mark the test with #[chyabrung::test]"))?;
    let fakes = test.get::<Fakes>().unwrap_or_else(|| {
        let new = Arc::new(Fakes::default());
        test.set(new.clone());
        new
    });
    fakes.0.lock().unwrap_or_else(|e| e.into_inner()).insert(name.to_string(), tempfile::tempdir()?);
    Ok(FakeDisk { name: name.into(), disk: Filesystems::current().disk(name)? })
}

/// A temporary disk made by [`fake`]. It has all methods of a [`Disk`].
#[derive(Debug, Clone)]
pub struct FakeDisk {
    name: String,
    disk: Disk,
}

impl Deref for FakeDisk {
    type Target = Disk;
    fn deref(&self) -> &Disk {
        &self.disk
    }
}

impl FakeDisk {
    async fn listing(&self) -> String {
        let files: Vec<String> = match self.disk.all_files("") {
            Ok(f) => f.try_collect().await.unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        if files.is_empty() {
            "The disk is empty.".into()
        } else {
            format!("Files on it: {}", files.join(", "))
        }
    }

    /// Fail the test unless the file is there.
    pub async fn assert_exists(&self, path: &str) {
        if !self.disk.exists(path).await.unwrap_or(false) {
            panic!("expected the file `{path}` on the disk `{}`. {}", self.name, self.listing().await);
        }
    }

    /// Fail the test if the file is there.
    pub async fn assert_missing(&self, path: &str) {
        if self.disk.exists(path).await.unwrap_or(false) {
            panic!("expected no file `{path}` on the disk `{}`", self.name);
        }
    }

    /// Fail the test unless the file holds exactly these bytes.
    pub async fn assert_contents(&self, path: &str, expected: impl Into<Contents>) {
        self.assert_exists(path).await;
        match self.disk.get_with_limit(path, u64::MAX).await {
            Ok(found) => assert_eq!(found, expected.into().0, "contents of `{path}` on the disk `{}`", self.name),
            Err(e) => panic!("could not read `{path}`: {}", e.message()),
        }
    }
}
