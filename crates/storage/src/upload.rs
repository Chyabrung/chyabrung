//! Saving uploaded files.

use crate::driver::{dir_path, guess_type, invalid_path, join};
use chyabrung_core::extract::UploadedFile;
use chyabrung_core::Result;
use futures_util::future::BoxFuture;
use std::future::{Future, IntoFuture};
use std::pin::Pin;

/// Adds `.store(...)` to [`UploadedFile`].
pub trait StoreUpload {
    /// Save the file in `directory` under a random name, with the extension
    /// that fits its contents. Gives the path, to keep in your database:
    ///
    /// ```ignore
    /// let path = form.avatar.store("avatars").disk("public").await?;
    /// ```
    ///
    /// Without `.disk(..)` it goes to the default disk.
    fn store(&self, directory: &str) -> Store;

    /// Save the file in `directory` as `name`. Never use `client_name()`
    /// for it: users control that name and could replace each other's files.
    fn store_as(&self, directory: &str, name: impl Into<String>) -> Store;
}

impl StoreUpload for UploadedFile {
    fn store(&self, directory: &str) -> Store {
        self.store_as(directory, format!("{}.{}", uuid::Uuid::new_v4().simple(), self.extension().unwrap_or("bin")))
    }

    fn store_as(&self, directory: &str, name: impl Into<String>) -> Store {
        Store { file: self.clone(), directory: directory.into(), name: name.into(), disk: None }
    }
}

/// An uploaded file being saved: `.await` it to get its path.
#[derive(Debug)]
#[must_use = "add `.await?` to save the file"]
pub struct Store {
    file: UploadedFile,
    directory: String,
    name: String,
    disk: Option<String>,
}

impl Store {
    /// Save it on the disk with this name.
    pub fn disk(mut self, name: &str) -> Self {
        self.disk = Some(name.into());
        self
    }
}

impl IntoFuture for Store {
    type Output = Result<String>;
    type IntoFuture = Pin<Box<dyn Future<Output = Result<String>> + Send>>;

    fn into_future(self) -> BoxFuture<'static, Result<String>> {
        Box::pin(async move {
            if self.name.contains('/') {
                return Err(invalid_path(&self.name));
            }
            let path = join(dir_path(&self.directory)?, &self.name);
            let disk = match &self.disk {
                Some(name) => crate::disk(name)?,
                None => crate::default_disk()?,
            };
            let content_type = match self.file.extension() {
                Some(_) => self.file.mime_type().to_string(),
                None => guess_type(&path),
            };
            disk.put_with_type(&path, self.file.bytes(), &content_type).await?;
            Ok(path)
        })
    }
}
