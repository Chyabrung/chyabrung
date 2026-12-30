//! Images in the size each screen needs: `{{ image("/assets/cat.jpg", alt="A cat") }}`
//! in a view. Needs the `images` feature.
//!
//! The smaller versions are made when a browser first asks for them, and kept
//! in `storage/cache/images`.

use crate::body::Body;
use crate::dev_page::escape;
use crate::error::{Error, Result};
use crate::extract::state::current_app;
use crate::request::{PathParams, Request};
use crate::response::{IntoResponse, Response};
use crate::static_files::file_at;
use bytes::Bytes;
use http::{header, HeaderValue};
use image::{ImageDecoder, ImageFormat, ImageReader, Limits};
use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

/// The widths that are made. Only these, so nobody can fill the disk.
const WIDTHS: [u32; 6] = [320, 480, 640, 960, 1280, 1920];
const CACHE_DIR: &str = "storage/cache/images";
pub(crate) const ROUTE: &str = "/_chy/image/{width}/{*path}";

fn format_of(path: &Path) -> Option<ImageFormat> {
    ImageFormat::from_path(path).ok().filter(|f| matches!(f, ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP))
}

/// Width and height, remembered until the file changes.
fn size_of(path: &Path) -> Result<(u32, u32)> {
    type Sizes = HashMap<PathBuf, (Option<SystemTime>, (u32, u32))>;
    static SIZES: OnceLock<Mutex<Sizes>> = OnceLock::new();
    let changed = std::fs::metadata(path)?.modified().ok();
    let mut sizes = SIZES.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner());
    match sizes.get(path) {
        Some((at, size)) if *at == changed => Ok(*size),
        _ => {
            let size = read_size(path).map_err(|e| Error::internal(format!("`{}` is not an image: {e}", path.display())))?;
            sizes.insert(path.to_path_buf(), (changed, size));
            Ok(size)
        }
    }
}

/// The size as it is shown: photos can carry a note to turn them.
fn read_size(path: &Path) -> image::ImageResult<(u32, u32)> {
    use image::metadata::Orientation::{Rotate270, Rotate270FlipH, Rotate90, Rotate90FlipH};
    let mut decoder = ImageReader::open(path)?.into_decoder()?;
    let (width, height) = decoder.dimensions();
    let turned = matches!(decoder.orientation(), Ok(Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH));
    Ok(if turned { (height, width) } else { (width, height) })
}

/// What `{{ image(...) }}` was given besides the address.
#[derive(Default)]
pub(crate) struct Options {
    pub alt: String,
    pub class: Option<String>,
    pub sizes: Option<String>,
    pub width: Option<u32>,
    pub eager: bool,
}

/// The `<img>` tag for the image served at `url`.
pub(crate) fn tag(url: &str, o: &Options) -> Result<String> {
    let app = current_app().ok_or_else(|| Error::internal("`image()` works in views shown by a request"))?;
    let path = file_at(&app, url).filter(|p| p.is_file()).ok_or_else(|| {
        Error::internal(format!("there is no image at `{url}`: `/assets/cat.jpg` is the file `public/cat.jpg`, with `.static_files(\"/assets\", \"public\")`"))
    })?;
    let mut attributes = format!("src=\"{}\"", escape(url));
    if format_of(&path).is_some() {
        let (width, height) = size_of(&path)?;
        let shown = o.width.unwrap_or(width).clamp(1, width.max(1));
        let shown_height = (u64::from(shown) * u64::from(height) / u64::from(width.max(1))).max(1);
        attributes.push_str(&format!(" width=\"{shown}\" height=\"{shown_height}\""));
        // Pages saved as files have no server to make the other sizes.
        let smaller: Vec<u32> = WIDTHS.into_iter().filter(|w| *w < width && crate::ssg::export_requested().is_none()).collect();
        if !smaller.is_empty() {
            let mut set: Vec<String> = smaller.iter().map(|w| format!("/_chy/image/{w}{} {w}w", encode(url))).collect();
            set.push(format!("{} {width}w", encode(url)));
            let sizes = o.sizes.clone().unwrap_or_else(|| format!("(max-width: {shown}px) 100vw, {shown}px"));
            attributes.push_str(&format!(" srcset=\"{}\" sizes=\"{}\"", escape(&set.join(", ")), escape(&sizes)));
        }
    }
    if let Some(class) = &o.class {
        attributes.push_str(&format!(" class=\"{}\"", escape(class)));
    }
    let loading = if o.eager { "fetchpriority=\"high\"" } else { "loading=\"lazy\"" };
    Ok(format!("<img {attributes} alt=\"{}\" {loading} decoding=\"async\">", escape(&o.alt)))
}

/// Spaces and commas would end an address inside `srcset`.
fn encode(url: &str) -> String {
    const SET: &percent_encoding::AsciiSet = &percent_encoding::CONTROLS.add(b' ').add(b',').add(b'"').add(b'<').add(b'>').add(b'?').add(b'#').add(b'%');
    percent_encoding::utf8_percent_encode(url, SET).to_string()
}

fn resize(path: &Path, format: ImageFormat, width: u32) -> Result<Vec<u8>> {
    let failed = |e: image::ImageError| Error::internal(format!("Cannot resize `{}`: {e}", path.display()));
    let mut reader = ImageReader::open(path)?;
    reader.set_format(format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_000);
    limits.max_image_height = Some(16_000);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(failed)?;
    // Phones save photos lying on their side, with a note to turn them.
    let turn = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut picture = image::DynamicImage::from_decoder(decoder).map_err(failed)?;
    picture.apply_orientation(turn);
    let picture = picture.resize(width, u32::MAX, image::imageops::FilterType::Triangle);
    let mut out = Cursor::new(Vec::new());
    if format == ImageFormat::Jpeg {
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80);
        picture.to_rgb8().write_with_encoder(encoder).map_err(failed)?;
    } else {
        picture.write_to(&mut out, format).map_err(failed)?;
    }
    Ok(out.into_inner())
}

/// The cached file of one size. A changed picture gets a new name.
fn cached_file(path: &Path, width: u32) -> Result<PathBuf> {
    let meta = std::fs::metadata(path)?;
    let changed = meta.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    let key = format!("{}|{}|{changed}|{width}", path.display(), meta.len());
    let hash = |s: &str| s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    let (whose, hash) = (hash(&path.display().to_string()), hash(&key));
    let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
    let extension = path.extension().and_then(|s| s.to_str()).unwrap_or("img");
    Ok(Path::new(CACHE_DIR).join(format!("{name}-{whose:016x}-{width}-{hash:016x}.{extension}")))
}

/// Delete what was made from earlier versions of the same picture, in this size.
fn forget_older(dir: &Path, file: &Path) {
    let Some(name) = file.file_name().and_then(|n| n.to_str()) else { return };
    let Some((same, _)) = name.rsplit_once('-') else { return };
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let other = entry.file_name();
        let other = other.to_string_lossy();
        let older = other.strip_prefix(same).is_some_and(|rest| rest.starts_with('-') && !rest.ends_with(".part"));
        if older && other != name {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn make(path: &Path, format: ImageFormat, width: u32) -> Result<Vec<u8>> {
    let file = cached_file(path, width)?;
    if let Ok(bytes) = std::fs::read(&file) {
        return Ok(bytes);
    }
    let bytes = resize(path, format, width)?;
    // Written whole and then renamed, so nobody reads half a picture.
    let part = file.with_extension(format!("{}.part", uuid::Uuid::new_v4()));
    let saved = std::fs::create_dir_all(CACHE_DIR).and_then(|()| std::fs::write(&part, &bytes)).and_then(|()| std::fs::rename(&part, &file));
    match saved {
        Ok(()) => forget_older(Path::new(CACHE_DIR), &file),
        Err(e) => tracing::debug!("cannot keep the resized image {}: {e}", file.display()),
    }
    Ok(bytes)
}

async fn answer(req: Request) -> Result<Response> {
    // Resizing uses a whole processor core: do only a few at a time.
    static WORKERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let not_found = || Error::not_found("Image not found");
    let params = req.extensions().get::<PathParams>();
    let width = params.and_then(|p| p.get("width")).and_then(|w| w.parse().ok()).filter(|w| WIDTHS.contains(w)).ok_or_else(not_found)?;
    let url = format!("/{}", params.and_then(|p| p.get("path")).unwrap_or_default().trim_start_matches('/'));
    let app = current_app().ok_or_else(not_found)?;
    let path = file_at(&app, &url).filter(|p| p.is_file()).ok_or_else(not_found)?;
    let format = format_of(&path).ok_or_else(not_found)?;
    let _permit = WORKERS.acquire().await.map_err(|_| Error::internal("The server is stopping"))?;
    let bytes = tokio::task::spawn_blocking(move || {
        // Never larger than the picture is.
        if size_of(&path)?.0 <= width { Ok(std::fs::read(&path)?) } else { make(&path, format, width) }
    })
    .await
    .map_err(|e| Error::internal(format!("Resizing failed: {e}")))??;
    let mut res = Response::new(Body::from(Bytes::from(bytes)));
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(format.to_mime_type()));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=86400"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    Ok(res)
}

pub(crate) async fn serve(req: Request) -> Response {
    answer(req).await.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_older_versions_are_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let names = ["cat-1-320-new.jpg", "cat-1-320-old.jpg", "cat-1-640-old.jpg", "cat-2-320-old.jpg", "cat-1-320-new.x.part"];
        for name in names {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        forget_older(dir.path(), &dir.path().join(names[0]));
        let left: Vec<_> = names.iter().filter(|n| dir.path().join(n).exists()).copied().collect();
        assert_eq!(left, [names[0], names[2], names[3], names[4]]);
    }
}
