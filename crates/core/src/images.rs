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
use crate::static_files::{file_at, serve_file, version_of};
use bytes::Bytes;
use http::{header, HeaderValue};
use image::codecs::{jpeg::JpegEncoder, png, webp};
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, ImageResult, Limits};
use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

/// The widths that are made. Only these, so nobody can fill the disk.
const WIDTHS: [u32; 6] = [320, 480, 640, 960, 1280, 1920];
/// The smaller versions of each picture are in a folder of their own in here.
const CACHE_DIR: &str = "storage/cache/images";
pub(crate) const ROUTE: &str = "/_chy/image/{width}/{*path}";
/// Larger pictures are shown as they are: a small file can hold a picture
/// that fills the memory once it is unpacked.
const MAX_SIDE: u32 = 16_000;
const MAX_UNPACKED: u64 = 160 * 1024 * 1024;
/// The most memory for reading a size. A PNG can have long texts before it.
const MAX_HEADER: u64 = 8 * 1024 * 1024;
/// The most pictures whose size is remembered.
const MAX_SIZES: usize = 10_000;

fn format_of(path: &Path) -> Option<ImageFormat> {
    ImageFormat::from_path(path).ok().filter(|f| matches!(f, ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP))
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Size {
    width: u32,
    height: u32,
    /// Whether smaller versions can be made.
    resizable: bool,
}

/// The size of a picture, remembered until the file changes. `None` when the
/// file is not a picture that can be read.
fn size_of(path: &Path) -> Result<Option<Size>> {
    type Sizes = HashMap<PathBuf, (Option<SystemTime>, Option<Size>)>;
    static SIZES: OnceLock<Mutex<Sizes>> = OnceLock::new();
    let sizes = || SIZES.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner());
    let changed = std::fs::metadata(path)?.modified().ok();
    if let Some((at, size)) = sizes().get(path) {
        if *at == changed {
            return Ok(*size);
        }
    }
    let size = read_size(path).map_err(|e| tracing::warn!("`{}` is not an image: {e}", path.display())).ok();
    let mut sizes = sizes();
    if sizes.len() >= MAX_SIZES {
        sizes.clear();
    }
    sizes.insert(path.to_path_buf(), (changed, size));
    Ok(size)
}

/// Open a picture. Its contents tell the format, not its name.
fn open(path: &Path) -> ImageResult<ImageReader<BufReader<File>>> {
    Ok(ImageReader::open(path)?.with_guessed_format()?)
}

fn header_limits() -> Limits {
    let mut limits = Limits::no_limits();
    limits.max_alloc = Some(MAX_HEADER);
    limits
}

/// The size as it is shown: photos can carry a note to turn them.
fn read_size(path: &Path) -> ImageResult<Size> {
    use Orientation::{Rotate270, Rotate270FlipH, Rotate90, Rotate90FlipH};
    let mut reader = open(path)?;
    reader.limits(header_limits());
    let format = reader.format();
    let mut decoder = reader.into_decoder()?;
    let (width, height) = decoder.dimensions();
    let fits = width.max(height) <= MAX_SIDE && decoder.total_bytes() <= MAX_UNPACKED;
    let resizable = fits && !is_animated(path, format)?;
    let turned = matches!(decoder.orientation(), Ok(Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH));
    let (width, height) = if turned { (height, width) } else { (width, height) };
    Ok(Size { width, height, resizable })
}

/// A smaller version would stand still.
fn is_animated(path: &Path, format: Option<ImageFormat>) -> ImageResult<bool> {
    let file = BufReader::new(File::open(path)?);
    match format {
        Some(ImageFormat::WebP) => Ok(webp::WebPDecoder::new(file)?.has_animation()),
        Some(ImageFormat::Png) => png::PngDecoder::with_limits(file, header_limits())?.is_apng(),
        _ => Ok(false),
    }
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
    // A file that is not a picture shows as a broken one; the page goes on.
    if let Some(Size { width, height, resizable }) = format_of(&path).map(|_| size_of(&path)).transpose()?.flatten() {
        let shown = o.width.unwrap_or(width).clamp(1, width.max(1));
        let shown_height = (u64::from(shown) * u64::from(height) / u64::from(width.max(1))).max(1);
        attributes.push_str(&format!(" width=\"{shown}\" height=\"{shown_height}\""));
        // Pages saved as files have no server to make the other sizes.
        let can_make = resizable && crate::ssg::export_requested().is_none();
        let smaller: Vec<u32> = WIDTHS.into_iter().filter(|w| *w < width && can_make).collect();
        if !smaller.is_empty() {
            // A changed picture gets a new address, so browsers can keep the old one.
            let address = match version_of(&path) {
                Some(version) => format!("{}?v={version}", encode(url)),
                None => encode(url),
            };
            let mut set: Vec<String> = smaller.iter().map(|w| format!("/_chy/image/{w}{address} {w}w")).collect();
            set.push(format!("{address} {width}w"));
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

/// The colors of a phone photo are described by a profile. Without it they
/// look pale.
fn profile_of(decoder: &mut impl ImageDecoder) -> Option<Vec<u8>> {
    decoder.icc_profile().ok().flatten().filter(|p| p.get(16..20) == Some(b"RGB "))
}

fn encode_with(mut encoder: impl ImageEncoder, profile: &Option<Vec<u8>>, picture: &DynamicImage) -> ImageResult<()> {
    if let Some(profile) = profile {
        // An encoder without profiles still gives a picture.
        let _ = encoder.set_icc_profile(profile.clone());
    }
    picture.write_with_encoder(encoder)
}

fn resize(path: &Path, width: u32) -> ImageResult<Vec<u8>> {
    let reader = open(path)?;
    let format = reader.format();
    let mut decoder = reader.into_decoder()?;
    // Phones save photos lying on their side, with a note to turn them.
    let turn = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let profile = profile_of(&mut decoder);
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(turn);
    // A quick first step keeps the good one below from using much memory.
    if picture.width() / 2 > width {
        picture = picture.thumbnail(width * 2, u32::MAX);
    }
    let picture = picture.resize(width, u32::MAX, image::imageops::FilterType::Triangle);
    let profile = profile.filter(|_| picture.color().has_color());

    let jpeg = || {
        let mut out = Vec::new();
        encode_with(JpegEncoder::new_with_quality(&mut out, 80), &profile, &picture.to_rgb8().into()).map(|()| out)
    };
    let mut out = Vec::new();
    match format {
        Some(ImageFormat::Jpeg) => return jpeg(),
        Some(ImageFormat::WebP) => {
            encode_with(webp::WebPEncoder::new_lossless(&mut out), &profile, &picture)?;
            // Only WebP without loss can be made, which is large for photos.
            if !picture.color().has_alpha() {
                let photo = jpeg()?;
                if photo.len() < out.len() {
                    return Ok(photo);
                }
            }
        }
        _ => {
            let encoder = png::PngEncoder::new_with_quality(&mut out, png::CompressionType::Default, png::FilterType::Adaptive);
            encode_with(encoder, &profile, &picture)?;
        }
    }
    Ok(out)
}

fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// The folder with the smaller versions of one picture.
fn folder_of(path: &Path) -> PathBuf {
    let full = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    Path::new(CACHE_DIR).join(format!("{:016x}", hash(&full.display().to_string())))
}

/// The cached file of one size. A changed picture gets a new name.
fn cached_file(path: &Path, width: u32) -> Result<PathBuf> {
    let meta = std::fs::metadata(path)?;
    let changed = meta.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    let key = format!("{}|{}|{changed}|{width}", path.display(), meta.len());
    Ok(folder_of(path).join(format!("{width}-{:016x}", hash(&key))))
}

/// Delete what was made from earlier versions of the same picture, in this size.
fn forget_older(file: &Path) {
    let (Some(dir), Some(name)) = (file.parent(), file.file_name().and_then(|n| n.to_str())) else { return };
    let Some((width, _)) = name.split_once('-') else { return };
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let other = entry.file_name();
        let other = other.to_string_lossy();
        let older = other.strip_prefix(width).is_some_and(|rest| rest.starts_with('-') && !rest.ends_with(".part"));
        if older && other != name {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Delete the smaller versions of a picture that was deleted or replaced.
pub(crate) fn forget(path: &Path) {
    let _ = std::fs::remove_dir_all(folder_of(path));
}

/// Whether any smaller versions were made.
pub(crate) fn any_made() -> bool {
    Path::new(CACHE_DIR).is_dir()
}

/// What to send for one width.
#[derive(Debug, PartialEq)]
enum Picture {
    Smaller(Vec<u8>),
    /// The file itself is the best answer.
    AsItIs,
}

/// A version made before. An empty file stands for [`Picture::AsItIs`].
fn made(path: &Path, width: u32) -> Result<Option<Picture>> {
    Ok(std::fs::read(cached_file(path, width)?).ok().map(|bytes| if bytes.is_empty() { Picture::AsItIs } else { Picture::Smaller(bytes) }))
}

fn make(path: &Path, width: u32) -> Result<Picture> {
    // Another request may have made it while this one waited.
    if let Some(picture) = made(path, width)? {
        return Ok(picture);
    }
    let file = cached_file(path, width)?;
    let original = std::fs::metadata(path)?.len();
    let smaller = resize(path, width)
        .map_err(|e| tracing::warn!("cannot resize `{}`: {e}", path.display()))
        .ok()
        .filter(|bytes| (bytes.len() as u64) < original);
    // Written whole and then renamed, so nobody reads half a picture.
    let part = file.with_extension(format!("{}.part", uuid::Uuid::new_v4()));
    let saved = std::fs::create_dir_all(folder_of(path))
        .and_then(|()| std::fs::write(&part, smaller.as_deref().unwrap_or_default()))
        .and_then(|()| std::fs::rename(&part, &file));
    match saved {
        Ok(()) => forget_older(&file),
        Err(e) => tracing::debug!("cannot keep the resized image {}: {e}", file.display()),
    }
    Ok(smaller.map_or(Picture::AsItIs, Picture::Smaller))
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work).await.map_err(|e| Error::internal(format!("Resizing failed: {e}")))?
}

async fn answer(req: Request) -> Result<Response> {
    // Resizing uses a whole processor core: do only a few at a time.
    static WORKERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let not_found = || Error::not_found("Image not found");
    let params = req.extensions().get::<PathParams>();
    let width = params.and_then(|p| p.get("width")).and_then(|w| w.parse().ok()).filter(|w| WIDTHS.contains(w)).ok_or_else(not_found)?;
    let url = format!("/{}", params.and_then(|p| p.get("path")).unwrap_or_default().trim_start_matches('/'));
    let asked = req.uri().query().and_then(|q| q.split('&').find_map(|p| p.strip_prefix("v="))).map(str::to_owned);
    let headers = req.headers().clone();
    let app = current_app().ok_or_else(not_found)?;
    let path = file_at(&app, &url).filter(|p| p.is_file()).ok_or_else(not_found)?;
    let format = format_of(&path).ok_or_else(not_found)?;
    let source = path.clone();
    let (ready, keep) = blocking(move || {
        let size = size_of(&source)?.ok_or_else(not_found)?;
        let keep = asked.is_some() && asked == version_of(&source);
        // Never larger than the picture is.
        let as_it_is = size.width <= width || !size.resizable;
        Ok((if as_it_is { Some(Picture::AsItIs) } else { made(&source, width)? }, keep))
    })
    .await?;
    let picture = match ready {
        Some(picture) => picture,
        None => {
            let permit = WORKERS.acquire().await.map_err(|_| Error::internal("The server is stopping"))?;
            let path = path.clone();
            blocking(move || {
                // Kept until the work is done, also when the visitor has left.
                let _permit = permit;
                make(&path, width)
            })
            .await?
        }
    };
    let mut res = match picture {
        Picture::Smaller(bytes) => {
            let format = image::guess_format(&bytes).unwrap_or(format);
            let mut res = Response::new(Body::from(Bytes::from(bytes)));
            res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(format.to_mime_type()));
            res.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
            res
        }
        // Sent in pieces: it can be very large.
        Picture::AsItIs => {
            let (Some(folder), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else { return Err(not_found()) };
            serve_file(folder, name, &headers).await
        }
    };
    if !res.status().is_client_error() {
        let cache = if keep { "public, max-age=31536000, immutable" } else { "no-cache" };
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    }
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
        let names = ["320-new", "320-old", "640-old", "320-new.x.part"];
        for name in names {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        forget_older(&dir.path().join(names[0]));
        let left: Vec<_> = names.iter().filter(|n| dir.path().join(n).exists()).copied().collect();
        assert_eq!(left, [names[0], names[2], names[3]]);
    }

    #[test]
    fn huge_pictures_are_not_unpacked() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("huge.png");
        // Only the start of a picture of 12 000 x 12 000 pixels (549 MB).
        let mut out = Vec::new();
        png::PngEncoder::new(&mut out).write_image(&[0; 4], 1, 1, image::ExtendedColorType::Rgba8).unwrap();
        out[16..24].copy_from_slice(&[12_000u32.to_be_bytes(), 12_000u32.to_be_bytes()].concat());
        let sum = out[12..29].iter().fold(!0u32, |mut c, b| {
            c ^= u32::from(*b);
            (0..8).for_each(|_| c = if c & 1 == 1 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 });
            c
        });
        out[29..33].copy_from_slice(&(!sum).to_be_bytes());
        std::fs::write(&path, out).unwrap();
        assert_eq!(size_of(&path).unwrap(), Some(Size { width: 12_000, height: 12_000, resizable: false }));
    }

    #[test]
    fn a_smaller_webp_photo_is_not_larger() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.webp");
        let mut n = 1u32;
        let photo = image::RgbImage::from_fn(900, 300, |_, _| {
            n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            image::Rgb([(n >> 24) as u8, (n >> 16) as u8, (n >> 8) as u8])
        });
        photo.save(&path).unwrap();
        assert_eq!(image::guess_format(&resize(&path, 320).unwrap()).unwrap(), ImageFormat::Jpeg);
        image::RgbaImage::new(900, 300).save(&path).unwrap();
        assert_eq!(image::guess_format(&resize(&path, 320).unwrap()).unwrap(), ImageFormat::WebP, "keeps what can be seen through");
    }

    #[test]
    fn colors_keep_their_profile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.jpg");
        let mut profile = vec![7u8; 200];
        profile[16..20].copy_from_slice(b"RGB ");
        let mut out = Vec::new();
        let photo = DynamicImage::from(image::RgbImage::new(900, 300));
        encode_with(JpegEncoder::new(&mut out), &Some(profile.clone()), &photo).unwrap();
        std::fs::write(&path, out).unwrap();
        let small = resize(&path, 320).unwrap();
        let mut decoder = ImageReader::new(std::io::Cursor::new(small)).with_guessed_format().unwrap().into_decoder().unwrap();
        assert_eq!(decoder.dimensions().0, 320);
        assert_eq!(decoder.icc_profile().unwrap(), Some(profile));
    }
}
