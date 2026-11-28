//! # chyabrung-storage
//!
//! One API for files on local disk, Amazon S3, Cloudflare R2 or any
//! S3-compatible service (MinIO, Backblaze B2, DigitalOcean Spaces).
//!
//! ```no_run
//! use chyabrung_storage::Storage;
//! # async fn run() -> chyabrung_core::Result<()> {
//! let disk = Storage::local("storage/app/public", "/storage");
//! disk.put("avatars/1.png", b"...".to_vec()).await?;
//! let url = disk.url("avatars/1.png"); // "/storage/avatars/1.png"
//!
//! let r2 = Storage::r2("account-id", "my-bucket", "key-id", "secret");
//! let link = r2.temporary_url("invoices/7.pdf", std::time::Duration::from_secs(600))?;
//! # Ok(()) }
//! ```

#![warn(missing_docs)]
#![forbid(unsafe_code)]

pub mod sigv4;

use bytes::Bytes;
use chyabrung_core::static_files::safe_join;
use chyabrung_core::{Error, Result};
use sigv4::Credentials;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// A storage backend.
#[async_trait::async_trait]
pub trait Driver: Send + Sync {
    /// Write a file.
    async fn put(&self, path: &str, data: Bytes, content_type: &str) -> Result<()>;
    /// Read a file (404 if missing).
    async fn get(&self, path: &str) -> Result<Bytes>;
    /// Delete a file (no error if missing).
    async fn delete(&self, path: &str) -> Result<()>;
    /// Whether a file exists.
    async fn exists(&self, path: &str) -> Result<bool>;
    /// List file paths under a prefix.
    async fn list(&self, prefix: &str) -> Result<Vec<String>>;
    /// Public URL.
    fn url(&self, path: &str) -> String;
    /// A time-limited URL (presigned for S3). Drivers that cannot make links
    /// expire must return an error rather than a permanent URL.
    fn temporary_url(&self, path: &str, expires: Duration) -> Result<String>;
}

fn clean(path: &str) -> Result<String> {
    let p = path.trim_start_matches('/');
    if p.is_empty() || p.split('/').any(|s| s == ".." || s.contains('\\') || s.contains('\0')) {
        return Err(Error::bad_request(format!("Invalid storage path `{path}`")));
    }
    Ok(p.to_string())
}

/// Files on the local filesystem.
#[derive(Debug, Clone)]
pub struct LocalDriver {
    root: PathBuf,
    base_url: String,
}

#[async_trait::async_trait]
impl Driver for LocalDriver {
    async fn put(&self, path: &str, data: Bytes, _ct: &str) -> Result<()> {
        let p = safe_join(&self.root, &clean(path)?).ok_or_else(|| Error::bad_request("Invalid storage path"))?;
        if let Some(parent) = p.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::write(&p, &data).await?;
        Ok(())
    }
    async fn get(&self, path: &str) -> Result<Bytes> {
        let p = safe_join(&self.root, &clean(path)?).ok_or_else(|| Error::bad_request("Invalid storage path"))?;
        match tokio::fs::read(&p).await {
            Ok(b) => Ok(Bytes::from(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(Error::not_found(format!("File `{path}` not found"))),
            Err(e) => Err(e.into()),
        }
    }
    async fn delete(&self, path: &str) -> Result<()> {
        let p = safe_join(&self.root, &clean(path)?).ok_or_else(|| Error::bad_request("Invalid storage path"))?;
        match tokio::fs::remove_file(&p).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
    async fn exists(&self, path: &str) -> Result<bool> {
        let p = safe_join(&self.root, &clean(path)?).ok_or_else(|| Error::bad_request("Invalid storage path"))?;
        Ok(tokio::fs::metadata(&p).await.map(|m| m.is_file()).unwrap_or(false))
    }
    async fn list(&self, prefix: &str) -> Result<Vec<String>> {
        let mut out = Vec::new();
        let mut stack = vec![self.root.clone()];
        while let Some(dir) = stack.pop() {
            let mut rd = match tokio::fs::read_dir(&dir).await {
                Ok(r) => r,
                Err(_) => continue,
            };
            while let Some(e) = rd.next_entry().await? {
                let p = e.path();
                if e.file_type().await?.is_dir() {
                    stack.push(p);
                } else if let Ok(rel) = p.strip_prefix(&self.root) {
                    let rel = rel.to_string_lossy().replace('\\', "/");
                    if rel.starts_with(prefix.trim_start_matches('/')) {
                        out.push(rel);
                    }
                }
            }
        }
        out.sort();
        Ok(out)
    }
    fn url(&self, path: &str) -> String {
        format!("{}/{}", self.base_url.trim_end_matches('/'), sigv4::encode_path(path.trim_start_matches('/')))
    }
    fn temporary_url(&self, _path: &str, _expires: Duration) -> Result<String> {
        // Files on a local disk are served publicly by `static_files`, so a
        // link to them never expires. Returning that as "temporary" would
        // make private files public.
        Err(Error::internal(
            "temporary_url needs the s3 disk (FILESYSTEM_DISK=s3); local files have no expiring links. \
             Keep private files outside the public folder and send them from a handler that checks access",
        ))
    }
}

/// S3 / R2 configuration.
#[derive(Debug, Clone)]
pub struct S3Config {
    /// Bucket name.
    pub bucket: String,
    /// Region (`auto` for R2).
    pub region: String,
    /// Custom endpoint (R2, MinIO). `None` = AWS.
    pub endpoint: Option<String>,
    /// Access key id.
    pub access_key: String,
    /// Secret access key.
    pub secret_key: String,
    /// Use path-style URLs (`endpoint/bucket/key`). Default for custom endpoints.
    pub path_style: bool,
    /// Public base URL for [`Driver::url`] (e.g. a CDN or R2 public bucket domain).
    pub public_url: Option<String>,
}

/// S3-compatible object storage.
#[derive(Debug, Clone)]
pub struct S3Driver {
    cfg: S3Config,
    creds: Credentials,
    http: reqwest::Client,
}

impl S3Driver {
    /// Create a driver.
    pub fn new(cfg: S3Config) -> Self {
        let creds = Credentials {
            access_key: cfg.access_key.clone(),
            secret_key: cfg.secret_key.clone(),
            region: cfg.region.clone(),
            service: "s3".into(),
        };
        // Without timeouts a stalled storage server would hang requests forever.
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { cfg, creds, http }
    }

    /// `(scheme+host, host, encoded path)` for an object key.
    fn location(&self, key: &str) -> (String, String, String) {
        let key_path = sigv4::encode_path(key);
        match &self.cfg.endpoint {
            Some(ep) => {
                let ep = ep.trim_end_matches('/');
                let host = ep.split("://").nth(1).unwrap_or(ep).to_string();
                if self.cfg.path_style {
                    (ep.to_string(), host, format!("/{}/{key_path}", self.cfg.bucket))
                } else {
                    let scheme = ep.split("://").next().unwrap_or("https");
                    let vhost = format!("{}.{host}", self.cfg.bucket);
                    (format!("{scheme}://{vhost}"), vhost, format!("/{key_path}"))
                }
            }
            None => {
                let host = format!("{}.s3.{}.amazonaws.com", self.cfg.bucket, self.cfg.region);
                (format!("https://{host}"), host, format!("/{key_path}"))
            }
        }
    }

    async fn request(
        &self,
        method: reqwest::Method,
        key: &str,
        query: Vec<(String, String)>,
        body: Bytes,
        content_type: Option<&str>,
    ) -> Result<reqwest::Response> {
        let (base, host, path) = if key.is_empty() {
            let (b, h, p) = self.location("x");
            (b, h, p.trim_end_matches('x').trim_end_matches('/').to_string() + "/")
        } else {
            self.location(key)
        };
        let now = chrono::Utc::now();
        let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let hash = sigv4::sha256_hex(&body);
        let mut headers = vec![
            ("host".to_string(), host),
            ("x-amz-content-sha256".to_string(), hash.clone()),
            ("x-amz-date".to_string(), amz_date.clone()),
        ];
        if let Some(ct) = content_type {
            headers.push(("content-type".to_string(), ct.to_string()));
        }
        let auth = sigv4::authorization(&self.creds, method.as_str(), &path, &query, &headers, &hash, now);
        let qs = sigv4::encode_query(&query);
        let url = if qs.is_empty() { format!("{base}{path}") } else { format!("{base}{path}?{qs}") };
        let mut req = self
            .http
            .request(method, url)
            .header("authorization", auth)
            .header("x-amz-content-sha256", hash)
            .header("x-amz-date", amz_date);
        if let Some(ct) = content_type {
            req = req.header("content-type", ct);
        }
        req.body(body)
            .send()
            .await
            .map_err(|e| Error::new(http_status(502), format!("Storage request failed: {e}")))
    }
}

fn http_status(code: u16) -> chyabrung_core::reexports::http::StatusCode {
    chyabrung_core::reexports::http::StatusCode::from_u16(code)
        .unwrap_or(chyabrung_core::reexports::http::StatusCode::BAD_GATEWAY)
}

async fn check(res: reqwest::Response, what: &str) -> Result<reqwest::Response> {
    if res.status().is_success() {
        return Ok(res);
    }
    let status = res.status().as_u16();
    let body = res.text().await.unwrap_or_default();
    let code = if status == 404 { 404 } else { 502 };
    Err(Error::new(http_status(code), format!("Storage {what} failed ({status}): {}", body.chars().take(300).collect::<String>())))
}

/// Extract `<Key>` values from a ListObjectsV2 response.
fn parse_keys(xml: &str) -> Vec<String> {
    xml.split("<Key>")
        .skip(1)
        .filter_map(|s| s.split("</Key>").next())
        .map(|s| s.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'"))
        .collect()
}

#[async_trait::async_trait]
impl Driver for S3Driver {
    async fn put(&self, path: &str, data: Bytes, ct: &str) -> Result<()> {
        let key = clean(path)?;
        let res = self.request(reqwest::Method::PUT, &key, vec![], data, Some(ct)).await?;
        check(res, "upload").await.map(|_| ())
    }
    async fn get(&self, path: &str) -> Result<Bytes> {
        let key = clean(path)?;
        let res = self.request(reqwest::Method::GET, &key, vec![], Bytes::new(), None).await?;
        let res = check(res, "download").await?;
        res.bytes().await.map_err(|e| Error::new(http_status(502), format!("Storage download failed: {e}")))
    }
    async fn delete(&self, path: &str) -> Result<()> {
        let key = clean(path)?;
        let res = self.request(reqwest::Method::DELETE, &key, vec![], Bytes::new(), None).await?;
        if res.status().as_u16() == 404 {
            return Ok(());
        }
        check(res, "delete").await.map(|_| ())
    }
    async fn exists(&self, path: &str) -> Result<bool> {
        let key = clean(path)?;
        let res = self.request(reqwest::Method::HEAD, &key, vec![], Bytes::new(), None).await?;
        match res.status().as_u16() {
            200..=299 => Ok(true),
            404 => Ok(false),
            s => Err(Error::new(http_status(502), format!("Storage exists check failed ({s})"))),
        }
    }
    async fn list(&self, prefix: &str) -> Result<Vec<String>> {
        let q = vec![("list-type".to_string(), "2".to_string()), ("prefix".to_string(), prefix.trim_start_matches('/').to_string())];
        let res = self.request(reqwest::Method::GET, "", q, Bytes::new(), None).await?;
        let xml = check(res, "list").await?.text().await.unwrap_or_default();
        Ok(parse_keys(&xml))
    }
    fn url(&self, path: &str) -> String {
        let key = path.trim_start_matches('/');
        match &self.cfg.public_url {
            Some(base) => format!("{}/{}", base.trim_end_matches('/'), sigv4::encode_path(key)),
            None => {
                let (base, _, p) = self.location(key);
                format!("{base}{p}")
            }
        }
    }
    fn temporary_url(&self, path: &str, expires: Duration) -> Result<String> {
        let key = clean(path)?;
        let (base, host, p) = self.location(&key);
        let secs = expires.as_secs().clamp(1, 604_800);
        let q = sigv4::presign_query(&self.creds, "GET", &host, &p, secs, chrono::Utc::now());
        Ok(format!("{base}{p}?{}", sigv4::encode_query(&q)))
    }
}

/// A storage disk. Cheap to clone; register with `App::state(storage)`.
#[derive(Clone)]
pub struct Storage {
    driver: Arc<dyn Driver>,
}

impl std::fmt::Debug for Storage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Storage").finish_non_exhaustive()
    }
}

impl Storage {
    /// A disk over any driver.
    pub fn new(driver: impl Driver + 'static) -> Self {
        Self { driver: Arc::new(driver) }
    }

    /// Local files in `root`, served under `base_url` (pair with `App::static_files(base_url, root)`).
    pub fn local(root: impl Into<PathBuf>, base_url: &str) -> Self {
        Self::new(LocalDriver { root: root.into(), base_url: base_url.to_string() })
    }

    /// Amazon S3 or any S3-compatible service.
    pub fn s3(cfg: S3Config) -> Self {
        Self::new(S3Driver::new(cfg))
    }

    /// Cloudflare R2.
    pub fn r2(account_id: &str, bucket: &str, access_key: &str, secret_key: &str) -> Self {
        Self::s3(S3Config {
            bucket: bucket.into(),
            region: "auto".into(),
            endpoint: Some(format!("https://{account_id}.r2.cloudflarestorage.com")),
            access_key: access_key.into(),
            secret_key: secret_key.into(),
            path_style: true,
            public_url: None,
        })
    }

    /// Configure from env. `FILESYSTEM_DISK` picks the disk:
    ///
    /// - `local` (default): files under `storage/app/public`, served at `/storage`;
    /// - `s3` (also Cloudflare R2, MinIO, DigitalOcean Spaces...): `AWS_BUCKET`,
    ///   `AWS_DEFAULT_REGION`, `AWS_ENDPOINT`, `AWS_ACCESS_KEY_ID`,
    ///   `AWS_SECRET_ACCESS_KEY`, `AWS_URL` (public base URL) and
    ///   `AWS_USE_PATH_STYLE_ENDPOINT`.
    ///
    /// Empty values and `null` count as unset.
    pub fn from_env() -> Result<Self> {
        Self::from_env_or_local("storage/app/public", "/storage")
    }

    /// Like [`Storage::from_env`], with the folder and URL prefix of the local disk.
    pub fn from_env_or_local(root: impl Into<std::path::PathBuf>, url: &str) -> Result<Self> {
        chyabrung_core::config::load_dotenv();
        let var = chyabrung_core::config::env_value;
        let req = |k: &str| var(k).ok_or_else(|| Error::internal(format!("Missing storage setting {k} in .env")));
        let disk = var("FILESYSTEM_DISK").unwrap_or_else(|| "local".into()).to_ascii_lowercase();
        match disk.as_str() {
            "local" | "public" => Ok(Self::local(root.into(), url)),
            "s3" => {
                let endpoint = var("AWS_ENDPOINT");
                let path_style = match var("AWS_USE_PATH_STYLE_ENDPOINT").map(|v| v.to_ascii_lowercase()) {
                    Some(v) => matches!(v.as_str(), "true" | "1" | "yes" | "on"),
                    None => endpoint.is_some(),
                };
                Ok(Self::s3(S3Config {
                    bucket: req("AWS_BUCKET")?,
                    region: var("AWS_DEFAULT_REGION").unwrap_or_else(|| "us-east-1".into()),
                    path_style,
                    endpoint,
                    access_key: req("AWS_ACCESS_KEY_ID")?,
                    secret_key: req("AWS_SECRET_ACCESS_KEY")?,
                    public_url: var("AWS_URL"),
                }))
            }
            other => Err(Error::internal(format!("Unknown FILESYSTEM_DISK `{other}` (expected local or s3)"))),
        }
    }

    /// Write data; the content type is guessed from the extension.
    pub async fn put(&self, path: &str, data: impl Into<Bytes>) -> Result<()> {
        let ct = mime_guess::from_path(path).first_or_octet_stream().to_string();
        self.driver.put(path, data.into(), &ct).await
    }
    /// Write data with an explicit content type.
    pub async fn put_with_type(&self, path: &str, data: impl Into<Bytes>, content_type: &str) -> Result<()> {
        self.driver.put(path, data.into(), content_type).await
    }
    /// Upload a local file.
    pub async fn put_file(&self, path: &str, local: impl AsRef<std::path::Path>) -> Result<()> {
        let data = tokio::fs::read(local).await?;
        self.put(path, data).await
    }
    /// Read a file.
    pub async fn get(&self, path: &str) -> Result<Bytes> {
        self.driver.get(path).await
    }
    /// Read a file as UTF-8.
    pub async fn get_string(&self, path: &str) -> Result<String> {
        let b = self.get(path).await?;
        String::from_utf8(b.to_vec()).map_err(|_| Error::internal(format!("File `{path}` is not UTF-8")))
    }
    /// Delete a file.
    pub async fn delete(&self, path: &str) -> Result<()> {
        self.driver.delete(path).await
    }
    /// Whether a file exists.
    pub async fn exists(&self, path: &str) -> Result<bool> {
        self.driver.exists(path).await
    }
    /// List files under a prefix.
    pub async fn list(&self, prefix: &str) -> Result<Vec<String>> {
        self.driver.list(prefix).await
    }
    /// Public URL of a file.
    pub fn url(&self, path: &str) -> String {
        self.driver.url(path)
    }
    /// A link that stops working after `expires` (at most 7 days). Only the
    /// s3 disk can make one; the local disk returns an error.
    pub fn temporary_url(&self, path: &str, expires: Duration) -> Result<String> {
        self.driver.temporary_url(path, expires)
    }
}

/// `storage: Storage` in a handler: the one registered with `.state(...)`.
impl chyabrung_core::FromRequestParts for Storage {
    async fn from_request_parts(parts: &mut chyabrung_core::reexports::http::request::Parts) -> chyabrung_core::Result<Self> {
        chyabrung_core::extract::state_from_parts(parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_driver() {
        let d = tempfile::tempdir().unwrap();
        let s = Storage::local(d.path(), "/storage");
        s.put("a/b.txt", "hello").await.unwrap();
        assert!(s.exists("a/b.txt").await.unwrap());
        assert_eq!(s.get_string("a/b.txt").await.unwrap(), "hello");
        assert_eq!(s.list("a/").await.unwrap(), vec!["a/b.txt"]);
        assert_eq!(s.url("a/b.txt"), "/storage/a/b.txt");
        // A public link must never be handed out as an expiring one.
        assert!(s.temporary_url("a/b.txt", Duration::from_secs(60)).is_err());
        assert!(s.put("../escape.txt", "x").await.is_err());
        s.delete("a/b.txt").await.unwrap();
        assert!(!s.exists("a/b.txt").await.unwrap());
        assert_eq!(s.get("a/b.txt").await.unwrap_err().status().as_u16(), 404);
    }

    #[test]
    fn s3_urls() {
        let aws = S3Driver::new(S3Config {
            bucket: "b".into(),
            region: "eu-west-1".into(),
            endpoint: None,
            access_key: "AK".into(),
            secret_key: "SK".into(),
            path_style: false,
            public_url: None,
        });
        assert_eq!(aws.url("x/y z.png"), "https://b.s3.eu-west-1.amazonaws.com/x/y%20z.png");
        let r2 = Storage::r2("acc", "bucket", "AK", "SK");
        let t = r2.temporary_url("f.pdf", Duration::from_secs(60)).unwrap();
        assert!(t.starts_with("https://acc.r2.cloudflarestorage.com/bucket/f.pdf?X-Amz-Algorithm=AWS4-HMAC-SHA256"));
        assert!(t.contains("X-Amz-Signature="));
        assert!(t.contains("%2Fauto%2Fs3%2Faws4_request"));
    }

    #[test]
    fn list_xml() {
        let xml = "<ListBucketResult><Contents><Key>a.txt</Key></Contents><Contents><Key>b&amp;c.txt</Key></Contents></ListBucketResult>";
        assert_eq!(parse_keys(xml), vec!["a.txt", "b&c.txt"]);
    }
}
