//! Amazon S3 and services that speak its protocol.

use crate::credentials::Provider;
use crate::driver::{
    guess_type, not_found, ByteStream, DeleteFailed, Driver, FileOptions, FileStream, Metadata, Paths, TemporaryUpload,
};
use crate::sigv4;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use bytes::{Bytes, BytesMut};
use chyabrung_core::time::Timestamp;
use chyabrung_core::reexports::http::StatusCode;
use chyabrung_core::{Error, Result};
use futures_util::stream::{self, StreamExt};
use md5::{Digest, Md5};
use reqwest::Method;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

/// Streams are uploaded in parts of this size. Every part must be the same
/// size, and there can be 10 000, so a file can be 160 GB.
const PART_SIZE: usize = 16 * 1024 * 1024;
/// S3 copies files up to this size in one request.
const MAX_COPY: u64 = 5 * 1024 * 1024 * 1024;
/// The longest a presigned URL can live: 7 days.
const MAX_EXPIRY: Duration = Duration::from_secs(604_800);
const ATTEMPTS: u32 = 3;

type Pairs = Vec<(String, String)>;

fn pair(k: &str, v: impl Into<String>) -> (String, String) {
    (k.to_string(), v.into())
}

/// Settings of a disk in an S3 bucket. Works with Amazon S3, Cloudflare R2,
/// DigitalOcean Spaces, Backblaze B2, MinIO and others.
///
/// ```
/// # use chyabrung_storage::S3Disk;
/// S3Disk::new("acme-documents", "eu-west-1")
///     .prefix("team")
///     .credentials("key", "secret")
///     .endpoint("https://objects.example.com")
///     .path_style()
///     .public_url("https://documents.example.com");
/// ```
#[derive(Clone)]
pub struct S3Disk {
    bucket: String,
    region: String,
    prefix: String,
    keys: Option<(String, String)>,
    endpoint: Option<String>,
    path_style: bool,
    public_url: Option<String>,
    connect_timeout: Duration,
    timeout: Option<Duration>,
    sse: Option<String>,
    kms_key_id: Option<String>,
    bucket_key: bool,
    storage_class: Option<String>,
}

impl std::fmt::Debug for S3Disk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3Disk").field("bucket", &self.bucket).field("region", &self.region).finish_non_exhaustive()
    }
}

impl S3Disk {
    /// The bucket `bucket` in `region`.
    pub fn new(bucket: impl Into<String>, region: impl Into<String>) -> Self {
        Self {
            bucket: bucket.into(),
            region: region.into(),
            prefix: String::new(),
            keys: None,
            endpoint: None,
            path_style: false,
            public_url: None,
            connect_timeout: Duration::from_millis(3100),
            timeout: None,
            sse: None,
            kms_key_id: None,
            bucket_key: false,
            storage_class: None,
        }
    }

    /// A Cloudflare R2 bucket of the account `account_id`.
    pub fn r2(bucket: impl Into<String>, account_id: &str) -> Self {
        Self::new(bucket, "auto").endpoint(format!("https://{account_id}.r2.cloudflarestorage.com")).path_style()
    }

    /// The `s3` disk described by the `AWS_*` settings.
    pub(crate) fn from_env() -> Result<Self> {
        let var = chyabrung_core::config::env_value;
        let bucket = var("AWS_BUCKET").ok_or_else(|| Error::internal("The s3 disk needs AWS_BUCKET in .env"))?;
        let mut disk = Self::new(bucket, var("AWS_DEFAULT_REGION").unwrap_or_else(|| "us-east-1".into()));
        disk.prefix = var("AWS_PREFIX").unwrap_or_default();
        disk.endpoint = var("AWS_ENDPOINT");
        disk.public_url = var("AWS_URL");
        disk.path_style = var("AWS_USE_PATH_STYLE_ENDPOINT")
            .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "on"));
        Ok(disk)
    }

    /// Keep every file under this prefix. Paths on the disk don't include it.
    pub fn prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    /// The access key and secret. Without them (or with empty ones) they
    /// are looked up like AWS tools do: `AWS_*` variables,
    /// `~/.aws/credentials`, then the ECS or EC2 role.
    pub fn credentials(mut self, access_key: impl Into<String>, secret_key: impl Into<String>) -> Self {
        let keys = (access_key.into(), secret_key.into());
        self.keys = (!keys.0.is_empty() && !keys.1.is_empty()).then_some(keys);
        self
    }

    /// The URL of a service other than Amazon S3.
    pub fn endpoint(mut self, url: impl Into<String>) -> Self {
        self.endpoint = Some(url.into());
        self
    }

    /// Put the bucket in the path (`host/bucket/file`) instead of the host
    /// name, which MinIO and some others need.
    pub fn path_style(mut self) -> Self {
        self.path_style = true;
        self
    }

    /// Where public files are reached, for example a CDN.
    pub fn public_url(mut self, url: impl Into<String>) -> Self {
        self.public_url = Some(url.into());
        self
    }

    /// The longest to wait for a connection (3.1 seconds by default).
    pub fn connect_timeout(mut self, t: Duration) -> Self {
        self.connect_timeout = t;
        self
    }

    /// The longest one request may take, including sending or reading the
    /// file. There is no limit by default.
    pub fn timeout(mut self, t: Duration) -> Self {
        self.timeout = Some(t);
        self
    }

    /// Ask S3 to encrypt every file: `AES256` or `aws:kms`.
    pub fn server_side_encryption(mut self, method: impl Into<String>) -> Self {
        self.sse = Some(method.into());
        self
    }

    /// The KMS key files are encrypted with.
    pub fn kms_key_id(mut self, id: impl Into<String>) -> Self {
        self.kms_key_id = Some(id.into());
        self
    }

    /// Use an S3 Bucket Key, which makes fewer (paid) requests to KMS.
    pub fn bucket_key_enabled(mut self) -> Self {
        self.bucket_key = true;
        self
    }

    /// The storage class of new files, like `STANDARD_IA`.
    pub fn storage_class(mut self, class: impl Into<String>) -> Self {
        self.storage_class = Some(class.into());
        self
    }

    pub(crate) fn driver(self) -> Result<S3Driver> {
        let mut http = reqwest::Client::builder().connect_timeout(self.connect_timeout);
        if let Some(t) = self.timeout {
            http = http.timeout(t);
        }
        let prefix = self.prefix.trim_matches('/');
        crate::driver::dir_path(prefix)?;
        Ok(S3Driver(Arc::new(Client {
            http: http.build().map_err(Error::from_err)?,
            keys: Provider::new(&self.region, self.keys.clone()),
            prefix: if prefix.is_empty() { String::new() } else { format!("{prefix}/") },
            cfg: self,
        })))
    }
}

struct Client {
    cfg: S3Disk,
    http: reqwest::Client,
    keys: Provider,
    /// Empty, or ending in `/`.
    prefix: String,
}

/// Where a request goes.
struct Location {
    /// Scheme and host.
    base: String,
    host: String,
    /// Encoded path.
    path: String,
}

impl Client {
    fn key(&self, path: &str) -> String {
        format!("{}{path}", self.prefix)
    }

    /// Scheme and host of the service.
    fn endpoint(&self) -> (String, String) {
        let endpoint = match &self.cfg.endpoint {
            Some(e) => e.trim_end_matches('/').to_string(),
            None => format!("https://s3.{}.amazonaws.com", self.cfg.region),
        };
        let (scheme, host) = endpoint.split_once("://").unwrap_or(("https", &endpoint));
        let default_port = if scheme == "http" { ":80" } else { ":443" };
        (scheme.to_string(), host.strip_suffix(default_port).unwrap_or(host).to_string())
    }

    fn location(&self, key: &str) -> Location {
        let key = sigv4::encode_path(key);
        let bucket = &self.cfg.bucket;
        let (scheme, host) = self.endpoint();
        let (host, path) = if self.cfg.path_style {
            (host, format!("/{bucket}/{key}"))
        } else {
            (format!("{bucket}.{host}"), format!("/{key}"))
        };
        Location { base: format!("{scheme}://{host}"), host, path }
    }

    /// Headers that go with every file written.
    fn write_headers(&self) -> Pairs {
        let mut h = Vec::new();
        if let Some(v) = &self.cfg.sse {
            h.push(pair("x-amz-server-side-encryption", v));
        }
        if let Some(v) = &self.cfg.kms_key_id {
            h.push(pair("x-amz-server-side-encryption-aws-kms-key-id", v));
        }
        if self.cfg.bucket_key {
            h.push(pair("x-amz-server-side-encryption-bucket-key-enabled", "true"));
        }
        if let Some(v) = &self.cfg.storage_class {
            h.push(pair("x-amz-storage-class", v));
        }
        h
    }

    /// Sign and send a request, trying again when the service is busy or
    /// can't be reached.
    async fn send(&self, method: Method, key: &str, query: Pairs, extra: Pairs, body: Bytes) -> Result<reqwest::Response> {
        let at = self.location(key);
        let hash = sigv4::sha256_hex(&body);
        let qs = sigv4::encode_query(&query);
        let url = if qs.is_empty() { format!("{}{}", at.base, at.path) } else { format!("{}{}?{qs}", at.base, at.path) };
        let mut attempt = 0;
        loop {
            attempt += 1;
            let creds = self.keys.get().await?;
            let now = Timestamp::now();
            let mut headers = extra.clone();
            headers.push(pair("host", &at.host));
            headers.push(pair("x-amz-content-sha256", &hash));
            headers.push(pair("x-amz-date", now.format("%Y%m%dT%H%M%SZ").to_string()));
            if let Some(t) = &creds.token {
                headers.push(pair("x-amz-security-token", t));
            }
            let auth = sigv4::authorization(&creds, method.as_str(), &at.path, &query, &headers, &hash, now);
            let mut req = self.http.request(method.clone(), &url).header("authorization", auth);
            for (k, v) in headers.iter().filter(|(k, _)| k != "host") {
                req = req.header(k, v);
            }
            let retry = attempt < ATTEMPTS;
            match req.body(body.clone()).send().await {
                Ok(res) if retry && matches!(res.status().as_u16(), 500 | 502 | 503 | 504) => {}
                Ok(res) => return Ok(res),
                Err(_) if retry => {}
                Err(e) => return Err(Error::new(StatusCode::BAD_GATEWAY, format!("Could not reach the storage service: {e}")).with_source(e)),
            }
            tokio::time::sleep(Duration::from_millis(100 << attempt)).await;
        }
    }

    /// Send a request that must succeed. `path` is the file it is about.
    async fn ok(&self, method: Method, path: &str, query: Pairs, extra: Pairs, body: Bytes) -> Result<reqwest::Response> {
        let res = self.send(method, &self.key(path), query, extra, body).await?;
        check(res, path).await
    }

    /// Like [`ok`](Self::ok), for requests S3 can answer with `200` and an
    /// error in the body.
    async fn ok_xml(&self, method: Method, path: &str, query: Pairs, extra: Pairs, body: Bytes) -> Result<String> {
        let xml = text(self.ok(method, path, query, extra, body).await?).await?;
        if xml.contains("<Error>") {
            return Err(failure(200, &xml));
        }
        Ok(xml)
    }

    async fn list_page(&self, prefix: &str, delimiter: bool, token: Option<String>) -> Result<Page> {
        let mut q = vec![pair("list-type", "2"), pair("prefix", prefix)];
        if delimiter {
            q.push(pair("delimiter", "/"));
        }
        if let Some(t) = token {
            q.push(pair("continuation-token", t));
        }
        let res = self.send(Method::GET, "", q, Vec::new(), Bytes::new()).await?;
        Ok(Page::parse(&text(check(res, prefix).await?).await?))
    }

    fn strip(&self, key: &str) -> String {
        key.strip_prefix(self.prefix.as_str()).unwrap_or(key).to_string()
    }

    async fn expiring(&self, method: &str, path: &str, expires: Duration, extra: Pairs, headers: &Pairs) -> Result<String> {
        if expires > MAX_EXPIRY {
            return Err(Error::internal("Temporary URLs on S3 can live for at most 7 days"));
        }
        let at = self.location(&self.key(path));
        let creds = self.keys.get().await?;
        let mut signed = headers.clone();
        signed.push(pair("host", &at.host));
        let q = sigv4::presign_query(&creds, method, &at.path, extra, &signed, expires.as_secs().max(1), Timestamp::now());
        Ok(format!("{}{}?{}", at.base, at.path, sigv4::encode_query(&q)))
    }
}

async fn text(res: reqwest::Response) -> Result<String> {
    res.text().await.map_err(broken)
}

fn broken(e: reqwest::Error) -> Error {
    Error::new(StatusCode::BAD_GATEWAY, format!("The connection to the storage service broke off: {e}")).with_source(e)
}

fn failure(status: u16, xml: &str) -> Error {
    let code = tag(xml, "Code").unwrap_or_default();
    let message = tag(xml, "Message").unwrap_or_default();
    Error::new(StatusCode::BAD_GATEWAY, format!("The storage service refused the request ({status} {code}) {message}").trim_end().to_string())
}

async fn check(res: reqwest::Response, path: &str) -> Result<reqwest::Response> {
    let status = res.status();
    if status.is_success() {
        return Ok(res);
    }
    let xml = res.text().await.unwrap_or_default();
    if status == reqwest::StatusCode::NOT_FOUND && tag(&xml, "Code").is_none_or(|c| c == "NoSuchKey") {
        return Err(not_found(path));
    }
    Err(failure(status.as_u16(), &xml))
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';') else { break };
        let entity = &rest[1..end];
        let number = match entity.strip_prefix("#x") {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => entity.strip_prefix('#').and_then(|n| n.parse().ok()),
        };
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ => match number.and_then(char::from_u32) {
                Some(c) => out.push(c),
                None => out.push_str(&rest[..=end]),
            },
        }
        rest = &rest[end + 1..];
    }
    out + rest
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if c.is_control() => out.push_str(&format!("&#{};", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// The raw contents of every `<name>` element.
fn elements<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    let (open, close) = (format!("<{name}>"), format!("</{name}>"));
    xml.split(open.as_str()).skip(1).filter_map(|s| s.split_once(close.as_str()).map(|(v, _)| v)).collect()
}

fn tag(xml: &str, name: &str) -> Option<String> {
    elements(xml, name).first().map(|v| unescape(v))
}

/// One answer to a listing.
struct Page {
    keys: Vec<String>,
    prefixes: Vec<String>,
    next: Option<String>,
}

impl Page {
    fn parse(xml: &str) -> Self {
        let next = if tag(xml, "IsTruncated").as_deref() == Some("true") { tag(xml, "NextContinuationToken") } else { None };
        Page {
            keys: elements(xml, "Contents").into_iter().filter_map(|c| tag(c, "Key")).collect(),
            prefixes: elements(xml, "CommonPrefixes").into_iter().filter_map(|c| tag(c, "Prefix")).collect(),
            next,
        }
    }
}

/// Cancels an unfinished multipart upload, so its parts don't stay in the
/// bucket (and on the bill).
struct Upload {
    client: Arc<Client>,
    path: String,
    id: String,
    done: bool,
}

impl Drop for Upload {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let (client, path, id) = (self.client.clone(), std::mem::take(&mut self.path), std::mem::take(&mut self.id));
            rt.spawn(async move {
                let q = vec![pair("uploadId", id)];
                if let Err(e) = client.ok(Method::DELETE, &path, q, Vec::new(), Bytes::new()).await {
                    tracing::warn!(path, "could not cancel an unfinished upload: {}", e.message());
                }
            });
        }
    }
}

/// The next `PART_SIZE` bytes; fewer at the end.
async fn next_part(data: &mut ByteStream, rest: &mut BytesMut) -> Result<Bytes> {
    while rest.len() < PART_SIZE {
        match data.try_next().await? {
            Some(chunk) => rest.extend_from_slice(&chunk),
            None => break,
        }
    }
    let n = rest.len().min(PART_SIZE);
    Ok(rest.split_to(n).freeze())
}

#[derive(Clone)]
pub(crate) struct S3Driver(Arc<Client>);

impl S3Driver {
    fn listing(&self, dir: &str, nested: bool, dirs: bool) -> Paths {
        let client = self.0.clone();
        let prefix = if dir.is_empty() { client.prefix.clone() } else { client.key(&format!("{dir}/")) };
        // A bucket has no directories, only keys with slashes in them.
        let pages = stream::try_unfold(Some(None::<String>), move |state| {
            let (client, prefix) = (client.clone(), prefix.clone());
            async move {
                let Some(token) = state else { return Ok::<_, Error>(None) };
                let page = client.list_page(&prefix, !nested, token).await?;
                let next = page.next.clone().map(Some);
                let mut found = Vec::new();
                if !dirs {
                    found.extend(page.keys.iter().filter(|k| !k.ends_with('/')).map(|k| client.strip(k)));
                } else if nested {
                    for key in &page.keys {
                        let inside = key.strip_prefix(prefix.as_str()).unwrap_or("");
                        found.extend(inside.match_indices('/').map(|(i, _)| client.strip(&key[..prefix.len() + i])));
                    }
                } else {
                    found.extend(page.prefixes.iter().map(|p| client.strip(p.trim_end_matches('/'))));
                }
                Ok(Some((found, next)))
            }
        });
        let mut seen = BTreeSet::new();
        Paths::new(pages.flat_map(move |page| {
            let found: Vec<Result<String>> = match page {
                Ok(paths) => paths.into_iter().filter(|p| !dirs || seen.insert(p.clone())).map(Ok).collect(),
                Err(e) => vec![Err(e)],
            };
            stream::iter(found)
        }))
    }

    async fn delete_keys(&self, keys: &[String]) -> Result<Vec<(String, Error)>> {
        let mut failures = Vec::new();
        for batch in keys.chunks(1000) {
            let objects: String = batch.iter().map(|k| format!("<Object><Key>{}</Key></Object>", escape(k))).collect();
            let body = Bytes::from(format!("<Delete><Quiet>true</Quiet>{objects}</Delete>"));
            let headers = vec![pair("content-md5", STANDARD.encode(Md5::digest(&body))), pair("content-type", "application/xml")];
            let answer = async {
                let res = self.0.send(Method::POST, "", vec![pair("delete", "")], headers, body).await?;
                text(check(res, "").await?).await
            };
            match answer.await {
                Ok(xml) => {
                    for e in elements(&xml, "Error") {
                        match tag(e, "Key") {
                            Some(key) => failures.push((self.0.strip(&key), failure(200, e))),
                            // It is about the whole request.
                            None => failures.extend(batch.iter().map(|k| (self.0.strip(k), failure(200, e)))),
                        }
                    }
                }
                Err(e) => failures.extend(batch.iter().map(|k| (self.0.strip(k), Error::new(e.status(), e.message())))),
            }
        }
        Ok(failures)
    }
}

#[async_trait::async_trait]
impl Driver for S3Driver {
    async fn read(&self, path: &str) -> Result<FileStream> {
        let res = self.0.ok(Method::GET, path, Vec::new(), Vec::new(), Bytes::new()).await?;
        let metadata = metadata(&res, path);
        Ok(FileStream { stream: ByteStream::new(res.bytes_stream().map(|r| r.map_err(broken))), metadata })
    }

    async fn read_range(&self, path: &str, first: u64, last: u64) -> Result<ByteStream> {
        let range = vec![pair("range", format!("bytes={first}-{last}"))];
        let res = self.0.ok(Method::GET, path, Vec::new(), range, Bytes::new()).await?;
        let partial = res.status() == reqwest::StatusCode::PARTIAL_CONTENT;
        let data = ByteStream::new(res.bytes_stream().map(|r| r.map_err(broken)));
        // Some services send the whole file anyway.
        Ok(if partial { data } else { data.part(first, last) })
    }

    async fn write(&self, path: &str, data: Bytes, content_type: &str) -> Result<()> {
        let mut headers = self.0.write_headers();
        headers.push(pair("content-type", content_type));
        self.0.ok(Method::PUT, path, Vec::new(), headers, data).await.map(|_| ())
    }

    async fn write_stream(&self, path: &str, mut data: ByteStream, content_type: &str) -> Result<()> {
        let mut rest = BytesMut::new();
        let first = next_part(&mut data, &mut rest).await?;
        if first.len() < PART_SIZE {
            return self.write(path, first, content_type).await;
        }
        let mut headers = self.0.write_headers();
        headers.push(pair("content-type", content_type));
        let xml = self.0.ok_xml(Method::POST, path, vec![pair("uploads", "")], headers, Bytes::new()).await?;
        let id = tag(&xml, "UploadId").ok_or_else(|| Error::new(StatusCode::BAD_GATEWAY, "The storage service did not start the upload"))?;
        let mut upload = Upload { client: self.0.clone(), path: path.to_string(), id: id.clone(), done: false };

        let mut parts = String::new();
        let mut part = first;
        let mut number = 1;
        while !part.is_empty() {
            let q = vec![pair("partNumber", number.to_string()), pair("uploadId", &id)];
            let res = self.0.ok(Method::PUT, path, q, Vec::new(), part).await?;
            let etag = header(&res, "etag").unwrap_or_default();
            parts.push_str(&format!("<Part><PartNumber>{number}</PartNumber><ETag>{}</ETag></Part>", escape(etag)));
            number += 1;
            part = next_part(&mut data, &mut rest).await?;
        }
        let body = format!("<CompleteMultipartUpload>{parts}</CompleteMultipartUpload>");
        self.0.ok_xml(Method::POST, path, vec![pair("uploadId", &id)], vec![pair("content-type", "application/xml")], body.into()).await?;
        upload.done = true;
        Ok(())
    }

    async fn metadata(&self, path: &str) -> Result<Metadata> {
        Ok(metadata(&self.0.ok(Method::HEAD, path, Vec::new(), Vec::new(), Bytes::new()).await?, path))
    }

    async fn delete(&self, path: &str) -> Result<()> {
        match self.0.ok(Method::DELETE, path, Vec::new(), Vec::new(), Bytes::new()).await {
            Err(e) if !e.is::<crate::NotFound>() => Err(e),
            _ => Ok(()),
        }
    }

    async fn delete_many(&self, paths: &[String]) -> Result<()> {
        let keys: Vec<String> = paths.iter().map(|p| self.0.key(p)).collect();
        DeleteFailed::check(self.delete_keys(&keys).await?)
    }

    fn files(&self, dir: &str, nested: bool) -> Paths {
        self.listing(dir, nested, false)
    }

    fn directories(&self, dir: &str, nested: bool) -> Paths {
        self.listing(dir, nested, true)
    }

    async fn make_directory(&self, dir: &str) -> Result<()> {
        if dir.is_empty() {
            return Ok(());
        }
        // An empty object whose name ends in `/` stands for the directory.
        self.0.ok(Method::PUT, &format!("{dir}/"), Vec::new(), self.0.write_headers(), Bytes::new()).await.map(|_| ())
    }

    async fn delete_directory(&self, dir: &str) -> Result<()> {
        let prefix = self.0.key(&format!("{dir}/"));
        let mut failures = Vec::new();
        let mut token = None;
        loop {
            let page = self.0.list_page(&prefix, false, token).await?;
            if !page.keys.is_empty() {
                failures.extend(self.delete_keys(&page.keys).await?);
            }
            token = page.next;
            if token.is_none() {
                return DeleteFailed::check(failures);
            }
        }
    }

    async fn copy(&self, from: &str, to: &str) -> Result<()> {
        let file = self.metadata(from).await?;
        if file.size > MAX_COPY {
            let file = self.read(from).await?;
            return self.write_stream(to, file.stream, &file.metadata.content_type).await;
        }
        let source = format!("/{}/{}", self.0.cfg.bucket, sigv4::encode_path(&self.0.key(from)));
        let mut headers = self.0.write_headers();
        headers.push(pair("x-amz-copy-source", source));
        self.0.ok_xml(Method::PUT, to, Vec::new(), headers, Bytes::new()).await.map(|_| ())
    }

    async fn url(&self, path: &str) -> Result<String> {
        let key = self.0.key(path);
        Ok(match &self.0.cfg.public_url {
            Some(base) => format!("{}/{}", base.trim_end_matches('/'), sigv4::encode_path(&key)),
            None => {
                let at = self.0.location(&key);
                format!("{}{}", at.base, at.path)
            }
        })
    }

    async fn temporary_url(&self, path: &str, expires: Duration, options: &FileOptions) -> Result<String> {
        let mut q = Vec::new();
        if let Some(d) = &options.disposition {
            q.push(pair("response-content-disposition", d));
        }
        if let Some(t) = &options.content_type {
            q.push(pair("response-content-type", t));
        }
        self.0.expiring("GET", path, expires, q, &Vec::new()).await
    }

    async fn temporary_upload_url(&self, path: &str, expires: Duration, content_type: Option<&str>) -> Result<TemporaryUpload> {
        let mut headers = self.0.write_headers();
        if let Some(t) = content_type {
            headers.push(pair("content-type", t));
        }
        let url = self.0.expiring("PUT", path, expires, Vec::new(), &headers).await?;
        Ok(TemporaryUpload { url, method: "PUT".into(), headers: headers.into_iter().collect() })
    }

    fn places(&self, path: &str) -> Vec<String> {
        // The bucket is in the host name or in the path; both are one place.
        let host = self.0.endpoint().1.to_ascii_lowercase();
        // Amazon has many addresses, and a bucket name exists only once there.
        let amazon = ["amazonaws.com", "amazonaws.com.cn"].into_iter().find(|name| host.ends_with(&format!(".{name}")));
        vec![format!("s3:{}/{}/{}", amazon.unwrap_or(&host), self.0.cfg.bucket, self.0.key(path))]
    }

    fn s3_bucket(&self) -> Option<S3Bucket> {
        Some(S3Bucket { bucket: self.0.cfg.bucket.clone(), client: self.0.clone() })
    }
}

fn header<'a>(res: &'a reqwest::Response, name: &str) -> Option<&'a str> {
    res.headers().get(name).and_then(|v| v.to_str().ok())
}

fn metadata(res: &reqwest::Response, path: &str) -> Metadata {
    Metadata {
        // `content_length()` is 0 for the answer to a HEAD request.
        size: header(res, "content-length").and_then(|v| v.parse().ok()).unwrap_or(0),
        last_modified: header(res, "last-modified")
            .and_then(|v| Timestamp::strptime("%a, %d %b %Y %H:%M:%S GMT", v).ok())
            .unwrap_or_else(|| std::time::UNIX_EPOCH.into()),
        content_type: header(res, "content-type").map(str::to_owned).unwrap_or_else(|| guess_type(path)),
    }
}

/// The bucket behind an S3 disk, for requests a disk has no method for:
///
/// ```no_run
/// # async fn run() -> chyabrung_core::Result<()> {
/// let uploads = chyabrung_storage::disk("uploads")?.s3_bucket()?;
/// let key = uploads.key("photos/hero.jpg")?;
///
/// uploads
///     .put(&key)
///     .query("tagging", "")
///     .body("<Tagging><TagSet><Tag><Key>kind</Key><Value>hero</Value></Tag></TagSet></Tagging>")
///     .send()
///     .await?;
/// # Ok(()) }
/// ```
///
/// Requests are signed with the disk's credentials, but don't include its
/// encryption and storage class settings.
#[derive(Clone)]
pub struct S3Bucket {
    /// The bucket's name.
    pub bucket: String,
    client: Arc<Client>,
}

impl std::fmt::Debug for S3Bucket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3Bucket").field("bucket", &self.bucket).finish_non_exhaustive()
    }
}

impl S3Bucket {
    /// The object key of a path on the disk, with the disk's prefix.
    pub fn key(&self, path: &str) -> Result<String> {
        Ok(self.client.key(crate::driver::file_path(path)?))
    }

    /// A request with any method. An empty key means the bucket itself.
    pub fn request(&self, method: Method, key: &str) -> S3Request {
        S3Request { client: self.client.clone(), method, key: key.into(), query: Vec::new(), headers: Vec::new(), body: Bytes::new() }
    }
    /// A `GET` request.
    pub fn get(&self, key: &str) -> S3Request {
        self.request(Method::GET, key)
    }
    /// A `HEAD` request.
    pub fn head(&self, key: &str) -> S3Request {
        self.request(Method::HEAD, key)
    }
    /// A `PUT` request.
    pub fn put(&self, key: &str) -> S3Request {
        self.request(Method::PUT, key)
    }
    /// A `POST` request.
    pub fn post(&self, key: &str) -> S3Request {
        self.request(Method::POST, key)
    }
    /// A `DELETE` request.
    pub fn delete(&self, key: &str) -> S3Request {
        self.request(Method::DELETE, key)
    }
}

/// A request to S3 being put together. See [`S3Bucket`].
#[must_use = "call `.send().await` to send the request"]
pub struct S3Request {
    client: Arc<Client>,
    method: Method,
    key: String,
    query: Pairs,
    headers: Pairs,
    body: Bytes,
}

impl std::fmt::Debug for S3Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3Request").field("method", &self.method).field("key", &self.key).finish_non_exhaustive()
    }
}

impl S3Request {
    /// Add a query parameter.
    pub fn query(mut self, name: &str, value: impl Into<String>) -> Self {
        self.query.push(pair(name, value));
        self
    }
    /// Add a header.
    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_ascii_lowercase(), value.into()));
        self
    }
    /// Set the body.
    pub fn body(mut self, body: impl Into<Bytes>) -> Self {
        self.body = body.into();
        self
    }
    /// Sign and send it. An answer other than success is an error.
    pub async fn send(self) -> Result<S3Response> {
        let res = self.client.send(self.method, &self.key, self.query, self.headers, self.body).await?;
        let res = check(res, &self.key).await?;
        let headers = res.headers().clone();
        Ok(S3Response { headers, body: res.bytes().await.map_err(broken)? })
    }
}

/// The answer to an [`S3Request`].
#[derive(Debug, Clone)]
pub struct S3Response {
    headers: chyabrung_core::reexports::http::HeaderMap,
    body: Bytes,
}

impl S3Response {
    /// A header.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }
    /// The body.
    pub fn bytes(&self) -> &Bytes {
        &self.body
    }
    /// The body as text (S3 answers in XML).
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn driver(disk: S3Disk) -> S3Driver {
        disk.credentials("AK", "SK").driver().unwrap()
    }

    #[tokio::test]
    async fn urls() {
        let aws = driver(S3Disk::new("b", "eu-west-1").prefix("/team/"));
        assert_eq!(aws.url("x/y z.png").await.unwrap(), "https://b.s3.eu-west-1.amazonaws.com/team/x/y%20z.png");
        let cdn = driver(S3Disk::new("b", "eu-west-1").public_url("https://cdn.test/"));
        assert_eq!(cdn.url("a.png").await.unwrap(), "https://cdn.test/a.png");

        let r2 = driver(S3Disk::r2("bucket", "acc"));
        let options = FileOptions { disposition: Some("inline".into()), content_type: None };
        let t = r2.temporary_url("f.pdf", Duration::from_secs(60), &options).await.unwrap();
        assert!(t.starts_with("https://acc.r2.cloudflarestorage.com/bucket/f.pdf?"), "{t}");
        assert!(t.contains("response-content-disposition=inline") && t.contains("X-Amz-Signature="));
        assert!(t.contains("%2Fauto%2Fs3%2Faws4_request"));
        assert!(r2.temporary_url("f", Duration::from_secs(604_801), &options).await.is_err());
    }

    #[tokio::test]
    async fn upload_urls_carry_the_encryption() {
        let d = driver(S3Disk::new("b", "r").server_side_encryption("aws:kms").kms_key_id("alias/x").bucket_key_enabled().storage_class("STANDARD_IA"));
        let up = d.temporary_upload_url("v.mp4", Duration::from_secs(60), Some("video/mp4")).await.unwrap();
        assert_eq!(up.headers["x-amz-server-side-encryption"], "aws:kms");
        assert_eq!(up.headers["content-type"], "video/mp4");
        assert_eq!(up.headers.len(), 5);
        assert!(up.url.contains("X-Amz-SignedHeaders=content-type%3Bhost%3Bx-amz-server-side-encryption%3B"), "{}", up.url);
    }

    #[test]
    fn one_bucket_is_one_place() {
        let place = |disk: S3Disk| driver(disk).places("a.txt");
        let ours = place(S3Disk::new("b", "eu-west-1"));
        assert_eq!(ours, place(S3Disk::new("b", "eu-west-1").endpoint("https://s3.amazonaws.com").path_style()));
        assert_ne!(ours, place(S3Disk::new("c", "eu-west-1")));
        assert_ne!(ours, place(S3Disk::new("b", "eu-west-1").endpoint("https://objects.example.com")));
        assert_ne!(ours, place(S3Disk::new("b", "eu-west-1").endpoint("https://s3.evilamazonaws.com")));
    }

    #[test]
    fn xml() {
        let page = Page::parse("<R><IsTruncated>true</IsTruncated><NextContinuationToken>t=</NextContinuationToken><Contents><Key>b&amp;c&#x20;d</Key></Contents><CommonPrefixes><Prefix>x/</Prefix></CommonPrefixes></R>");
        assert_eq!((page.keys, page.prefixes, page.next), (vec!["b&c d".to_string()], vec!["x/".to_string()], Some("t=".to_string())));
        assert_eq!(unescape(&escape("a<&>\"\u{1}é")), "a<&>\"\u{1}é");
    }
}
