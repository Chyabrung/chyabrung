//! Uploaded files as fields of an input type.

use super::fields::{self, FieldError, Part};
use super::{FromRequest, Multipart};
use crate::error::Result;
use crate::form::SubmittedForm;
use crate::request::Request;
use bytes::Bytes;
use serde::de::{DeserializeOwned, Deserializer, Visitor};
use serde::Deserialize;
use std::cell::RefCell;
use std::fmt;
use std::path::Path;

/// A file sent with a form. Use it as a field of a `#[derive(Validate)]`
/// input type; the form needs `enctype="multipart/form-data"`:
///
/// ```ignore
/// #[derive(Deserialize, Validate)]
/// struct UpdateAvatar {
///     #[validate(required, image, max_kilobytes = 2048)]
///     avatar: UploadedFile,
/// }
///
/// async fn update(form: UpdateAvatar) -> Result<String> {
///     form.avatar.store("avatars").disk("public").await
/// }
/// ```
///
/// Use `Option<UploadedFile>` for a file that may be left out and
/// `Vec<UploadedFile>` for several. The whole form must fit in
/// [`App::body_limit`](crate::App::body_limit) (2 MiB by default).
#[derive(Clone)]
pub struct UploadedFile {
    client_name: String,
    client_type: Option<String>,
    data: Bytes,
}

impl fmt::Debug for UploadedFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UploadedFile").field("client_name", &self.client_name).field("size", &self.data.len()).finish()
    }
}

impl UploadedFile {
    /// A file made in code, for tests.
    pub fn new(client_name: impl Into<String>, data: impl Into<Bytes>) -> Self {
        Self { client_name: client_name.into(), client_type: None, data: data.into() }
    }

    /// The file's name on the user's computer. The user controls it: show
    /// it, but never save the file under it.
    pub fn client_name(&self) -> &str {
        &self.client_name
    }

    /// The type the browser claims the file has. Don't trust it; see
    /// [`mime_type`](Self::mime_type).
    pub fn client_mime_type(&self) -> Option<&str> {
        self.client_type.as_deref()
    }

    /// The size in bytes.
    pub fn size(&self) -> u64 {
        self.data.len() as u64
    }

    /// The contents.
    pub fn bytes(&self) -> &Bytes {
        &self.data
    }

    /// The extension that fits the file's contents, like `png` or `pdf`.
    ///
    /// Plain text has nothing that tells its kinds apart, so there the name
    /// decides between `csv`, `tsv`, `md`, `json`, `log` and `txt`. `None`
    /// for unknown contents and for files a browser would run as a page
    /// (HTML, SVG, scripts).
    pub fn extension(&self) -> Option<&'static str> {
        if let Some(kind) = infer::get(&self.data) {
            let ext = kind.extension();
            let ext = if ext == "jpeg" { "jpg" } else { ext };
            let page = kind.matcher_type() == infer::MatcherType::Text || crate::static_files::is_active_extension(ext);
            return (!page).then_some(ext);
        }
        let text = std::str::from_utf8(&self.data).ok().filter(|t| !t.is_empty() && !t.contains('\0'))?;
        if text.trim_start_matches('\u{feff}').trim_start().starts_with('<') {
            return None;
        }
        let named = Path::new(&self.client_name).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        Some(["csv", "tsv", "md", "json", "log"].into_iter().find(|e| *e == named).unwrap_or("txt"))
    }

    /// The type that fits the file's contents, like `image/png`.
    pub fn mime_type(&self) -> &'static str {
        match self.extension() {
            Some(ext) => mime_guess::from_ext(ext).first_raw().unwrap_or("application/octet-stream"),
            None => "application/octet-stream",
        }
    }

    /// Whether the contents are an image browsers show (JPEG, PNG, GIF,
    /// WebP, AVIF or BMP). SVG doesn't count, because it can hold scripts.
    pub fn is_image(&self) -> bool {
        matches!(self.extension(), Some("jpg" | "png" | "gif" | "webp" | "avif" | "bmp"))
            && imagesize::blob_size(&self.data).is_ok_and(|size| size.width > 0 && size.height > 0)
    }
}

/// The name that asks the form reader for a file instead of text.
pub(super) const FILE: &str = "$chyabrung::UploadedFile";

thread_local! {
    /// Hands a file from the deserializer to `UploadedFile`, since serde
    /// itself has no way to pass one. Set and taken within one call.
    static HANDOFF: RefCell<Option<UploadedFile>> = const { RefCell::new(None) };
}

impl<'de> Deserialize<'de> for UploadedFile {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct FileVisitor;
        impl Visitor<'_> for FileVisitor {
            type Value = UploadedFile;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an uploaded file (send the form as `multipart/form-data`)")
            }
            fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<UploadedFile, E> {
                HANDOFF.with(|h| h.borrow_mut().take()).ok_or_else(|| E::invalid_type(serde::de::Unexpected::Unit, &self))
            }
        }
        d.deserialize_newtype_struct(FILE, FileVisitor)
    }
}

impl crate::openapi::ToSchema for UploadedFile {
    fn schema(_: &mut crate::openapi::Components) -> serde_json::Value {
        serde_json::json!({ "type": "string", "format": "binary" })
    }
}

/// Give a file to the `UploadedFile` asking for one.
pub(super) fn hand_over<'de, V: Visitor<'de>, E: serde::de::Error>(file: UploadedFile, v: V) -> std::result::Result<V::Value, E> {
    HANDOFF.with(|h| *h.borrow_mut() = Some(file));
    v.visit_unit()
}

/// Read a `multipart/form-data` body into `T`. A file input the user left
/// empty counts as missing.
pub(crate) async fn read_form<T: DeserializeOwned>(req: Request) -> Result<std::result::Result<T, FieldError>> {
    let submitted = req.extensions().get::<SubmittedForm>().cloned();
    let mut form = Multipart::from_request(req).await?;
    let mut sent = Vec::new();
    let mut typed = Vec::new();
    while let Some(field) = form.next_field().await? {
        let Some(name) = field.name().map(str::to_owned) else { continue };
        let part = match field.file_name().map(str::to_owned) {
            Some(client_name) => {
                let client_type = field.content_type();
                let data = field.bytes().await?;
                if client_name.is_empty() && data.is_empty() {
                    continue;
                }
                Part::File(UploadedFile { client_name, client_type, data })
            }
            None => {
                let text = field.text().await?;
                typed.push((name.trim_end_matches("[]").to_string(), text.clone()));
                Part::Text(text)
            }
        };
        sent.push((name, part));
    }
    if let Some(s) = submitted {
        s.remember_values(typed);
    }
    Ok(fields::read(&sent))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::body::Body;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01";

    #[derive(Debug, Deserialize)]
    struct Album {
        title: String,
        year: u16,
        cover: UploadedFile,
        back: Option<UploadedFile>,
        #[serde(default)]
        photos: Vec<UploadedFile>,
        #[serde(default)]
        tags: Vec<String>,
    }

    fn text(name: &str, v: &str) -> Vec<u8> {
        format!("--XX\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{v}\r\n").into_bytes()
    }
    fn file(name: &str, file: &str, data: &[u8]) -> Vec<u8> {
        let mut b = format!("--XX\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{file}\"\r\n\r\n").into_bytes();
        b.extend_from_slice(data);
        b.extend_from_slice(b"\r\n");
        b
    }
    fn request(parts: &[Vec<u8>]) -> Request {
        let mut body = parts.concat();
        body.extend_from_slice(b"--XX--\r\n");
        http::Request::builder()
            .method("POST")
            .header("content-type", "multipart/form-data; boundary=XX")
            .body(Body::from(body))
            .unwrap()
    }

    #[tokio::test]
    async fn reads_text_and_files_into_a_struct() {
        let req = request(&[
            text("title", "Trip"),
            text("year", "2026"),
            file("cover", "a.jpg", PNG),
            file("back", "", b""),
            file("photos[]", "1.png", PNG),
            file("photos[]", "2.txt", b"hi"),
            text("tags", "x"),
            text("tags", "y"),
        ]);
        let a: Album = read_form(req).await.unwrap().unwrap();
        assert_eq!((a.title.as_str(), a.year), ("Trip", 2026));
        assert_eq!((a.cover.client_name(), a.cover.extension(), a.cover.is_image()), ("a.jpg", Some("png"), true));
        assert!(a.back.is_none());
        assert_eq!(a.photos.len(), 2);
        assert_eq!(a.photos[1].bytes(), "hi");
        assert_eq!(a.tags, ["x", "y"]);
    }

    #[tokio::test]
    async fn text_is_not_a_file() {
        let e = read_form::<Album>(request(&[text("title", "T"), text("year", "1"), text("cover", "x")])).await.unwrap().unwrap_err();
        assert!(e.to_string().contains("expected a file"), "{e}");
        let e = serde_json::from_str::<Album>(r#"{"title":"a","year":1,"cover":null}"#).unwrap_err();
        assert!(e.to_string().contains("an uploaded file"), "{e}");
    }

    #[test]
    fn extension_comes_from_the_contents() {
        let ext = |name: &str, data: &[u8]| UploadedFile::new(name, data.to_vec()).extension();
        assert_eq!(ext("x.html", PNG), Some("png"));
        assert_eq!(ext("x.csv", b"a,b"), Some("csv"));
        assert_eq!(ext("x.html", b"plain"), Some("txt"));
        for page in ["<html><body>", "<svg onload=x>", "  <script>", "<?xml version=\"1.0\"?>", "#!/bin/sh\n"] {
            assert_eq!(ext("x.png", page.as_bytes()), None, "{page}");
        }
        assert_eq!(ext("x.png", &[0, 1, 2, 3]), None);
        assert!(!UploadedFile::new("x.png", &PNG[..16]).is_image(), "only the start of a picture");
    }
}
