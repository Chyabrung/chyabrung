use crate::{self as storage, *};
use chyabrung_core::clock::travel;
use chyabrung_core::duration::DurationExt;
use chyabrung_core::reexports::http::{self, HeaderMap, Method, StatusCode};
use chyabrung_core::now;
use chyabrung_core::test_run::scope;
use chyabrung_core::{App, AppService, Body, IntoResponse, Request, RequestExt, Response};
use futures_util::stream::{self, StreamExt};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

async fn list(paths: Result<Paths>) -> Vec<String> {
    paths.unwrap().try_collect().await.unwrap()
}

/// What every kind of disk must do the same way.
async fn conformance(d: &Disk) {
    d.put("a/one.txt", "one").await.unwrap();
    d.put("a/b/two words&.json", br#"{"n":2}"#).await.unwrap();
    d.put("top.csv", String::from("x,y")).await.unwrap();
    assert_eq!(d.get("a/one.txt").await.unwrap(), "one");
    assert_eq!(d.json::<BTreeMap<String, u8>>("a/b/two words&.json").await.unwrap()["n"], 2);
    d.put("a/one.txt", "ONE!").await.unwrap();
    assert_eq!(d.get_string("a/one.txt").await.unwrap(), "ONE!");

    let m = d.metadata("top.csv").await.unwrap();
    assert_eq!((m.size, m.content_type.as_str()), (3, "text/csv"));
    assert!(m.last_modified.diff_in_seconds(now()).abs() < 60);
    assert!(d.exists("top.csv").await.unwrap() && d.missing("a").await.unwrap() && d.missing("nope").await.unwrap());

    assert!(d.get("nope").await.unwrap_err().is::<NotFound>());
    assert!(d.size("nope").await.unwrap_err().is::<NotFound>());
    assert!(d.copy("nope", "x").await.unwrap_err().is::<NotFound>());
    assert!(d.move_to("nope", "x").await.unwrap_err().is::<NotFound>());
    assert!(d.get("../x").await.unwrap_err().is::<InvalidPath>());
    assert!(d.put("/x", "").await.unwrap_err().is::<InvalidPath>());
    assert!(d.get_with_limit("top.csv", 2).await.unwrap_err().is::<TooLarge>());

    assert_eq!(list(d.files("")).await, ["top.csv"]);
    assert_eq!(list(d.files("a")).await, ["a/one.txt"]);
    assert_eq!(list(d.all_files("a/")).await, ["a/b/two words&.json", "a/one.txt"]);
    assert_eq!(list(d.directories("")).await, ["a"]);
    assert_eq!(list(d.all_directories("")).await, ["a", "a/b"]);
    assert!(list(d.files("nowhere")).await.is_empty());
    d.make_directory("empty/inner").await.unwrap();
    d.make_directory("empty/inner").await.unwrap();
    assert_eq!(list(d.directories("empty")).await, ["empty/inner"]);
    assert!(list(d.all_files("empty")).await.is_empty());

    d.copy("top.csv", "copies/top.csv").await.unwrap();
    d.move_to("top.csv", "moved/top.csv").await.unwrap();
    d.move_to("moved/top.csv", "moved/top.csv").await.unwrap();
    assert!(d.missing("top.csv").await.unwrap());
    assert_eq!(d.get("copies/top.csv").await.unwrap(), d.get("moved/top.csv").await.unwrap());

    d.write_stream("s.bin", stream::iter([Ok::<_, std::io::Error>("ab".into()), Ok("cd".into())])).await.unwrap();
    assert_eq!(d.get("s.bin").await.unwrap(), "abcd");
    let broken = stream::iter([Ok("x".into()), Err(std::io::Error::other("cut off"))]);
    assert!(d.write_stream("s.bin", broken).await.is_err());
    assert_eq!(d.get("s.bin").await.unwrap(), "abcd", "a broken stream keeps the old file");

    for (first, last, part) in [(0, 0, "a"), (1, 2, "bc"), (3, 3, "d"), (0, 3, "abcd")] {
        let mut data = d.driver.read_range("s.bin", first, last).await.unwrap();
        let mut got = Vec::new();
        while let Some(chunk) = data.try_next().await.unwrap() {
            got.extend(chunk);
        }
        assert_eq!(got, part.as_bytes());
    }

    d.delete("nope").await.unwrap();
    d.delete_many(["s.bin", "nope", "a/b/two words&.json"]).await.unwrap();
    assert!(d.missing("s.bin").await.unwrap() && d.missing("a/b/two words&.json").await.unwrap());
    assert!(d.delete_directory("").await.is_err());
    for dir in ["a", "copies", "moved", "empty", "nowhere"] {
        d.delete_directory(dir).await.unwrap();
    }
    assert!(list(d.all_files("")).await.is_empty() && list(d.all_directories("")).await.is_empty());
}

fn temp() -> (tempfile::TempDir, Disk) {
    let dir = tempfile::tempdir().unwrap();
    let disk = build(LocalDisk::new(dir.path().join("root"))).unwrap();
    (dir, disk)
}

#[tokio::test]
async fn local_disk() {
    let (_dir, d) = temp();
    conformance(&d).await;
    assert!(d.path("a/x.txt").unwrap().unwrap().ends_with("root/a/x.txt"));
    assert!(d.path("").unwrap().unwrap().ends_with("root"));
    assert!(d.url("a").await.is_err() && d.temporary_url("a", 1.minutes()).await.is_err());
    assert!(d.s3_bucket().is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn links_out_of_the_disk_are_refused() {
    let (dir, d) = temp();
    d.put("in.txt", "x").await.unwrap();
    std::fs::write(dir.path().join("secret"), "s").unwrap();
    std::os::unix::fs::symlink(dir.path(), dir.path().join("root/out")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("root/in.txt"), dir.path().join("root/ok.txt")).unwrap();
    assert!(d.get("out/secret").await.unwrap_err().is::<InvalidPath>());
    assert!(d.put("out/new", "x").await.unwrap_err().is::<InvalidPath>());
    assert_eq!(d.get("ok.txt").await.unwrap(), "x");
    assert_eq!(list(d.all_files("")).await, ["in.txt", "ok.txt"]);
}

#[tokio::test]
async fn files_move_between_disks() {
    let ((_a, a), (_b, b)) = (temp(), temp());
    a.put("x.txt", "hi").await.unwrap();
    a.copy_to_disk(&b, "x.txt").await.unwrap();
    a.move_to_disk_as(&b, "x.txt", "old/x.txt").await.unwrap();
    assert!(a.missing("x.txt").await.unwrap());
    assert_eq!(list(b.all_files("")).await, ["old/x.txt", "x.txt"]);
    // The same folder twice is the same file: moving must not delete it.
    let again = build(LocalDisk::new(b.path("").unwrap().unwrap())).unwrap();
    b.move_to_disk(&again, "x.txt").await.unwrap();
    assert_eq!(b.get("x.txt").await.unwrap(), "hi");
    // Also when one path is written another way.
    let root = b.path("").unwrap().unwrap();
    let other = build(LocalDisk::new(root.join("..").join("root"))).unwrap();
    b.move_to_disk(&other, "x.txt").await.unwrap();
    assert_eq!(b.get("x.txt").await.unwrap(), "hi");
}

/// A local disk whose reads take a moment, like one far away.
struct Slow(Disk, Arc<tokio::sync::Notify>);

#[async_trait::async_trait]
impl Driver for Slow {
    async fn read(&self, path: &str) -> Result<FileStream> {
        let file = self.0.read_stream(path).await?;
        self.1.notify_one();
        let wait = stream::once(tokio::time::sleep(Duration::from_millis(150))).filter_map(|()| async { None });
        Ok(FileStream { stream: ByteStream::new(wait.chain(file.stream)), metadata: file.metadata })
    }
    async fn write(&self, path: &str, data: Bytes, _: &str) -> Result<()> {
        self.0.put(path, data).await
    }
    async fn write_stream(&self, path: &str, data: ByteStream, _: &str) -> Result<()> {
        self.0.write_stream(path, data).await
    }
    async fn metadata(&self, path: &str) -> Result<Metadata> {
        self.0.metadata(path).await
    }
    async fn delete(&self, path: &str) -> Result<()> {
        self.0.delete(path).await
    }
    fn files(&self, _: &str, _: bool) -> Paths {
        unimplemented!()
    }
    fn directories(&self, _: &str, _: bool) -> Paths {
        unimplemented!()
    }
    async fn make_directory(&self, dir: &str) -> Result<()> {
        self.0.make_directory(dir).await
    }
    async fn delete_directory(&self, dir: &str) -> Result<()> {
        self.0.delete_directory(dir).await
    }
    async fn url(&self, _: &str) -> Result<String> {
        unimplemented!()
    }
    async fn temporary_url(&self, _: &str, _: Duration, _: &FileOptions) -> Result<String> {
        unimplemented!()
    }
    async fn temporary_upload_url(&self, _: &str, _: Duration, _: Option<&str>) -> Result<TemporaryUpload> {
        unimplemented!()
    }
}

#[tokio::test]
async fn an_old_copy_never_replaces_a_newer_file() {
    let ((_a, new), (_b, old)) = (temp(), temp());
    let started = Arc::new(tokio::sync::Notify::new());
    let both = Filesystems::from_env()
        .add_disk("new", new.clone())
        .add_disk("old", Disk::custom(Slow(old.clone(), started.clone())))
        .add_disk("both", ReadThroughDisk::new("new", "old"))
        .disk("both")
        .unwrap();
    for change in ["put", "delete", "delete_many", "delete_directory"] {
        old.put("d/a.txt", "old").await.unwrap();
        let reader = both.clone();
        let reading = tokio::spawn(async move { reader.get("d/a.txt").await });
        started.notified().await;
        match change {
            "put" => both.put("d/a.txt", "new").await.unwrap(),
            "delete" => both.delete("d/a.txt").await.unwrap(),
            "delete_many" => both.delete_many(["d/a.txt"]).await.unwrap(),
            _ => both.delete_directory("d").await.unwrap(),
        }
        assert_eq!(reading.await.unwrap().unwrap(), "old");
        let left = both.exists("d/a.txt").await.unwrap();
        assert_eq!(left, change == "put", "{change}");
        if left {
            assert_eq!(both.get("d/a.txt").await.unwrap(), "new");
        }
        both.delete("d/a.txt").await.unwrap();
    }
}

#[tokio::test]
async fn read_through() {
    let ((_a, new), (_b, old)) = (temp(), temp());
    let disks = |d: ReadThroughDisk| {
        Filesystems::from_env().add_disk("new", new.clone()).add_disk("old", old.clone()).add_disk("both", d).disk("both").unwrap()
    };
    conformance(&disks(ReadThroughDisk::new("new", "old"))).await;

    old.put("a.txt", "old").await.unwrap();
    let still = disks(ReadThroughDisk::new("new", "old").without_promotion());
    assert_eq!(still.get("a.txt").await.unwrap(), "old");
    assert!(new.missing("a.txt").await.unwrap());

    let both = disks(ReadThroughDisk::new("new", "old"));
    assert!(both.exists("a.txt").await.unwrap());
    assert_eq!(both.get("a.txt").await.unwrap(), "old");
    assert_eq!(new.get("a.txt").await.unwrap(), "old", "promoted");
    both.delete("a.txt").await.unwrap();
    assert!(both.missing("a.txt").await.unwrap() && old.missing("a.txt").await.unwrap());

    // A folder in the way makes the promotion fail.
    old.put("b", "old").await.unwrap();
    new.put("b/file", "x").await.unwrap();
    assert_eq!(both.get("b").await.unwrap(), "old");
    assert!(disks(ReadThroughDisk::new("new", "old").throw_on_promotion_failure()).get("b").await.is_err());

    let looped = Filesystems::from_env().add_disk("x", ReadThroughDisk::new("x", "x"));
    assert!(looped.disk("x").unwrap_err().message().contains("itself"));
}

async fn ask(app: &AppService, method: Method, url: &str, headers: &[(&str, &str)], body: &'static str) -> (StatusCode, HeaderMap, Bytes) {
    let mut req = http::Request::builder().method(method).uri(url);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let (parts, body) = app.call(req.body(Body::from(body)).unwrap()).await.into_parts();
    (parts.status, parts.headers, body.to_bytes().await.unwrap())
}

#[tokio::test]
async fn disks_over_http() {
    scope(async {
        let public = fake("public").unwrap();
        let local = fake("local").unwrap();
        public.put("a b.txt", "hi").await.unwrap();
        public.put("x.html", "<script>").await.unwrap();
        public.put("routed.txt", "file").await.unwrap();
        local.put("invoices/1.pdf", "pdf").await.unwrap();
        let app = App::bare()
            .routes(|route| {
                route.get("/storage/routed.txt", || async { "route" });
                route.get("/download/{id}", |chyabrung_core::Path(id): chyabrung_core::Path<String>| async move {
                    storage::disk("local")?.download(&format!("invoices/{id}.pdf")).map(|f| f.name("Räkning.pdf"))
                });
            })
            .storage(Filesystems::from_env())
            .into_service()
            .unwrap();
        let get = |url: String| {
            let app = app.clone();
            async move { ask(&app, Method::GET, &url, &[], "").await }
        };

        let url = storage::disk("public").unwrap().url("a b.txt").await.unwrap();
        assert_eq!(url, "/storage/a%20b.txt");
        let (status, headers, body) = get(url).await;
        assert_eq!((status.as_u16(), &body[..]), (200, &b"hi"[..]));
        assert!(headers.contains_key("etag"));
        assert_eq!(get("/storage/x.html".into()).await.1["content-security-policy"], "sandbox");
        assert_eq!(get("/storage/routed.txt".into()).await.2, "route");
        for missing in ["/storage/nope", "/storage/", "/storage/..%2f..%2fCargo.toml", "/storage"] {
            assert_eq!(get(missing.into()).await.0, 404, "{missing}");
        }

        let (status, headers, body) = get("/download/1".into()).await;
        assert_eq!((status.as_u16(), &body[..]), (200, &b"pdf"[..]));
        assert_eq!(headers["content-type"], "application/pdf");
        assert_eq!(headers["content-disposition"], "attachment; filename=\"R_kning.pdf\"; filename*=UTF-8''R%C3%A4kning%2Epdf");
        assert_eq!(get("/download/2".into()).await.0, 404);

        // Private files need a signature that fits.
        assert_eq!(get("/private-storage/invoices/1.pdf".into()).await.0, 403);
        assert!(local.url("invoices/1.pdf").await.is_err());
        let url = local.temporary_url("invoices/1.pdf", 5.minutes()).await.unwrap();
        assert_eq!(get(url.clone()).await.0, 200);
        assert_eq!(get(url.replace("1.pdf", "2.pdf")).await.0, 403);
        assert_eq!(get(url.replace("/private-storage", "/storage")).await.0, 403);
        assert_eq!(get(format!("{url}&type=text/html")).await.0, 403);
        assert_eq!(ask(&app, Method::PUT, &url, &[], "hacked").await.0, 403);
        let named = local.response("invoices/1.pdf").unwrap().name("a.pdf").content_type("text/plain").temporary_url(5.minutes()).await.unwrap();
        let (_, headers, _) = get(named).await;
        assert_eq!((&headers["content-disposition"], &headers["content-type"]), (&"inline; filename=\"a.pdf\"".parse().unwrap(), &"text/plain".parse().unwrap()));

        // Uploads.
        let up = local.temporary_upload_url_with_type("in/v.mp4", 5.minutes(), "video/mp4").await.unwrap();
        assert_eq!((up.method.as_str(), up.headers["content-type"].as_str()), ("PUT", "video/mp4"));
        assert_eq!(ask(&app, Method::PUT, &up.url, &[("content-type", "text/html")], "v").await.0, 403);
        assert_eq!(ask(&app, Method::PUT, &up.url, &[("content-type", "video/mp4")], "v").await.0, 200);
        local.assert_contents("in/v.mp4", "v").await;
        assert_eq!(get(up.url).await.0, 403);
        assert_eq!(ask(&app, Method::PUT, "/storage/a.txt", &[], "x").await.0, 403);
        assert_eq!(ask(&app, Method::DELETE, "/storage/a.txt", &[], "").await.0, 405);

        travel(6.minutes());
        assert_eq!(get(url).await.0, 403, "expired");
    })
    .await;
}

#[tokio::test]
async fn fakes_belong_to_one_test() {
    scope(async {
        let s3 = fake("s3").unwrap();
        storage::disk("s3").unwrap().put("a.txt", "x").await.unwrap();
        s3.assert_exists("a.txt").await;
        s3.assert_missing("b.txt").await;
        scope(async { fake("s3").unwrap().assert_missing("a.txt").await }).await;
    })
    .await;
    assert!(fake("s3").is_err());
    assert!(storage::disk("nope").unwrap_err().message().contains("add_disk"));
}

#[tokio::test]
async fn uploads_are_stored() {
    scope(async {
        let public = fake("public").unwrap();
        let file = chyabrung_core::extract::UploadedFile::new("../evil.html", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec());
        let path = file.store("avatars").disk("public").await.unwrap();
        assert!(path.starts_with("avatars/") && path.ends_with(".png") && path.len() == 44, "{path}");
        public.assert_exists(&path).await;
        assert_eq!(file.store_as("avatars", "7.png").disk("public").await.unwrap(), "avatars/7.png");
        assert!(file.store_as("avatars", file.client_name()).disk("public").await.is_err());
    })
    .await;
}

// ---- S3 ----------------------------------------------------------------------

type Objects = Arc<Mutex<BTreeMap<String, (Bytes, String)>>>;

#[derive(Clone, Default)]
struct Server {
    objects: Objects,
    /// Parts of unfinished uploads.
    parts: Arc<Mutex<BTreeMap<u32, Bytes>>>,
    /// Method, URL and headers of each request.
    log: Arc<Mutex<Vec<(String, HeaderMap)>>>,
    /// Requests to answer with `503` first.
    busy: Arc<Mutex<u32>>,
}

impl Server {
    /// A small S3 with one bucket, `box`, that pages listings after 2 keys.
    async fn answer(self, req: Request) -> Response {
        self.log.lock().unwrap().push((format!("{} {}", req.method(), req.uri()), req.headers().clone()));
        assert!(req.header("authorization").is_some_and(|a| a.contains("Credential=AK/")));
        {
            let mut busy = self.busy.lock().unwrap();
            if *busy > 0 {
                *busy -= 1;
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
        }
        let path = percent_encoding::percent_decode_str(req.uri().path()).decode_utf8().unwrap().into_owned();
        let key = path.strip_prefix("/box/").unwrap().to_string();
        let q: BTreeMap<String, String> = serde_urlencoded::from_str(req.uri().query().unwrap_or("")).unwrap();
        let (method, headers) = (req.method().clone(), req.headers().clone());
        let body = req.into_body().to_bytes().await.unwrap();
        let hash = headers["x-amz-content-sha256"].to_str().unwrap();
        assert_eq!(hash, crate::sigv4::sha256_hex(&body));
        let content_type = || headers.get("content-type").map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
        let missing = || (StatusCode::NOT_FOUND, "<Error><Code>NoSuchKey</Code></Error>").into_response();
        let mut objects = self.objects.lock().unwrap();
        match method.as_str() {
            "GET" if key.is_empty() => {
                let (prefix, after) = (q["prefix"].clone(), q.get("continuation-token").cloned().unwrap_or_default());
                let mut entries = std::collections::BTreeSet::new();
                for k in objects.keys().filter(|k| k.starts_with(&prefix)) {
                    match k[prefix.len()..].find('/').filter(|_| q.contains_key("delimiter")) {
                        Some(i) => entries.insert((k[..prefix.len() + i + 1].to_string(), true)),
                        None => entries.insert((k.clone(), false)),
                    };
                }
                let rest: Vec<_> = entries.into_iter().filter(|(k, _)| *k > after).collect();
                let mut xml = format!("<R><IsTruncated>{}</IsTruncated>", rest.len() > 2);
                for (k, dir) in rest.iter().take(2) {
                    let k = k.replace('&', "&amp;");
                    xml += &if *dir { format!("<CommonPrefixes><Prefix>{k}</Prefix></CommonPrefixes>") } else { format!("<Contents><Key>{k}</Key></Contents>") };
                }
                if rest.len() > 2 {
                    xml += &format!("<NextContinuationToken>{}</NextContinuationToken>", rest[1].0.replace('&', "&amp;"));
                }
                (xml + "</R>").into_response()
            }
            "GET" | "HEAD" => match objects.get(&key) {
                Some((data, ct)) => http::Response::builder()
                    .header("content-type", ct)
                    .header("content-length", data.len())
                    .header("last-modified", now().format("%a, %d %b %Y %H:%M:%S GMT"))
                    .body(if method == Method::HEAD { Body::empty() } else { data.clone().into() })
                    .unwrap(),
                None => missing(),
            },
            "PUT" if q.contains_key("partNumber") => {
                self.parts.lock().unwrap().insert(q["partNumber"].parse().unwrap(), body);
                ([("etag", "\"e\"")], "").into_response()
            }
            "PUT" if headers.contains_key("x-amz-copy-source") => {
                let from = percent_encoding::percent_decode_str(headers["x-amz-copy-source"].to_str().unwrap()).decode_utf8().unwrap().into_owned();
                match objects.get(from.strip_prefix("/box/").unwrap()).cloned() {
                    Some(o) => {
                        objects.insert(key, o);
                        "<CopyObjectResult/>".into_response()
                    }
                    None => missing(),
                }
            }
            "PUT" => {
                objects.insert(key, (body, content_type()));
                "".into_response()
            }
            "POST" if q.contains_key("uploads") => "<R><UploadId>U1</UploadId></R>".into_response(),
            "POST" if q.contains_key("uploadId") => {
                let parts = std::mem::take(&mut *self.parts.lock().unwrap());
                assert_eq!(String::from_utf8_lossy(&body).matches("<Part>").count(), parts.len());
                objects.insert(key, (parts.into_values().flatten().collect::<Vec<u8>>().into(), "x/y".into()));
                "<R/>".into_response()
            }
            "POST" if q.contains_key("delete") => {
                assert!(headers.contains_key("content-md5"));
                let xml = String::from_utf8(body.to_vec()).unwrap();
                let mut errors = String::new();
                for k in xml.split("<Key>").skip(1).map(|s| s.split("</Key>").next().unwrap()) {
                    if k.contains("down") {
                        return "<Error><Code>InternalError</Code><Message>try later</Message></Error>".into_response();
                    }
                    if k.contains("locked") {
                        errors += &format!("<Error><Key>{k}</Key><Code>AccessDenied</Code><Message>no</Message></Error>");
                    } else {
                        objects.remove(&k.replace("&amp;", "&"));
                    }
                }
                format!("<R>{errors}</R>").into_response()
            }
            "DELETE" if q.contains_key("uploadId") => {
                self.parts.lock().unwrap().clear();
                StatusCode::NO_CONTENT.into_response()
            }
            "DELETE" => {
                objects.remove(&key);
                StatusCode::NO_CONTENT.into_response()
            }
            other => panic!("{other}"),
        }
    }

    async fn start(&self) -> S3Disk {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let this = self.clone();
        let app = App::bare().routes(|route| {
            route.any("/{*path}", move |req: Request| this.clone().answer(req));
        });
        tokio::spawn(chyabrung_core::serve(listener, app.into_service().unwrap(), std::future::pending()));
        S3Disk::new("box", "auto").credentials("AK", "SK").endpoint(format!("http://{addr}")).path_style()
    }
}

#[tokio::test]
async fn s3_disk() {
    let server = Server::default();
    let disk = server.start().await;
    conformance(&build(disk.clone()).unwrap()).await;
    conformance(&build(disk.clone().prefix("team")).unwrap()).await;

    let d = build(disk.prefix("team").server_side_encryption("AES256").storage_class("STANDARD_IA")).unwrap();
    d.put("may.pdf", "x").await.unwrap();
    assert_eq!(server.objects.lock().unwrap().keys().collect::<Vec<_>>(), ["team/may.pdf"]);
    let (_, headers) = server.log.lock().unwrap().last().unwrap().clone();
    assert_eq!((&headers["x-amz-server-side-encryption"], &headers["x-amz-storage-class"]), (&"AES256".parse().unwrap(), &"STANDARD_IA".parse().unwrap()));
    assert!(headers["authorization"].to_str().unwrap().contains("x-amz-storage-class"), "signed");
    assert!(d.url("may.pdf").await.unwrap().ends_with("/box/team/may.pdf"));
    assert!(d.path("may.pdf").unwrap().is_none());

    *server.busy.lock().unwrap() = 2;
    assert_eq!(d.get("may.pdf").await.unwrap(), "x", "tries again when busy");

    let e = d.delete_many(["may.pdf", "locked.pdf"]).await.unwrap_err();
    let failed: Vec<_> = e.downcast_ref::<DeleteFailed>().unwrap().failures().map(|(p, e)| (p, e.message().contains("AccessDenied"))).collect();
    assert_eq!(failed, [("locked.pdf", true)]);
    assert!(d.missing("may.pdf").await.unwrap());
    let e = d.delete_many(["a.pdf", "down.pdf"]).await.unwrap_err();
    assert_eq!(e.downcast_ref::<DeleteFailed>().unwrap().failures().count(), 2, "an error about the whole request");

    let bucket = d.s3_bucket().unwrap();
    let key = bucket.key("raw.txt").unwrap();
    bucket.put(&key).header("Content-Type", "text/plain").body("raw").send().await.unwrap();
    assert_eq!(bucket.get(&key).send().await.unwrap().text(), "raw");
    assert_eq!(d.get("raw.txt").await.unwrap(), "raw");
}

#[tokio::test]
async fn a_service_may_leave_out_the_size() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let service = App::bare().routes(|route| {
        route.any("/{*path}", || async { Response::new(Body::from_stream(stream::iter([Ok::<_, std::io::Error>(Bytes::from("hello"))]))) });
    });
    tokio::spawn(chyabrung_core::serve(listener, service.into_service().unwrap(), std::future::pending()));
    let disk = build(S3Disk::new("box", "auto").credentials("AK", "SK").endpoint(endpoint).path_style()).unwrap();
    let app = App::bare().routes(move |route| {
        route.get("/file", move || {
            let disk = disk.clone();
            async move { disk.response("a.txt") }
        });
    });
    let app = app.into_service().unwrap();
    for headers in [&[][..], &[("range", "bytes=0-1")][..]] {
        let (status, headers, body) = ask(&app, Method::GET, "/file", headers, "").await;
        assert_eq!((status.as_u16(), &body[..]), (200, &b"hello"[..]));
        assert!(!headers.contains_key("content-length"));
    }
}

#[tokio::test]
async fn disks_in_one_bucket_share_their_files() {
    let server = Server::default();
    let config = server.start().await;
    let (a, b) = (build(config.clone()).unwrap(), build(config.clone()).unwrap());
    a.put("x.txt", "hi").await.unwrap();
    a.move_to_disk(&b, "x.txt").await.unwrap();
    assert_eq!(b.get("x.txt").await.unwrap(), "hi");
    // The same file, seen from a folder of the bucket.
    a.put("team/y.txt", "yo").await.unwrap();
    a.move_to_disk_as(&build(config.clone().prefix("team")).unwrap(), "team/y.txt", "y.txt").await.unwrap();
    assert_eq!(a.get("team/y.txt").await.unwrap(), "yo");
    a.move_to_disk_as(&b, "x.txt", "z.txt").await.unwrap();
    assert!(a.missing("x.txt").await.unwrap() && a.exists("z.txt").await.unwrap());

    // A read-through disk and each of its own two disks.
    let (_dir, old) = temp();
    let disks = Filesystems::from_env().add_disk("new", config).add_disk("old", old.clone()).add_disk("both", ReadThroughDisk::new("new", "old"));
    let (both, new) = (disks.disk("both").unwrap(), disks.disk("new").unwrap());
    both.put("b.txt", "1").await.unwrap();
    both.move_to_disk(&new, "b.txt").await.unwrap();
    assert_eq!(new.get("b.txt").await.unwrap(), "1");
    both.move_to_disk(&old, "b.txt").await.unwrap();
    assert_eq!(old.get("b.txt").await.unwrap(), "1");
}

#[tokio::test]
async fn s3_uploads_large_streams_in_parts() {
    let server = Server::default();
    let d = build(server.start().await).unwrap();
    let chunk = Bytes::from(vec![7u8; 5 * 1024 * 1024]);
    let chunks = |n: usize| (0..n).map(|_| Ok::<_, std::io::Error>(chunk.clone())).collect::<Vec<_>>();
    d.write_stream("big.bin", stream::iter(chunks(7))).await.unwrap();
    assert_eq!(d.size("big.bin").await.unwrap(), 35 * 1024 * 1024);
    assert_eq!(server.log.lock().unwrap().iter().filter(|(l, _)| l.contains("partNumber")).count(), 3);
    assert!(d.get("big.bin").await.unwrap_err().is::<TooLarge>());

    let mut broken = chunks(5);
    broken.push(Err(std::io::Error::other("cut off")));
    assert!(d.write_stream("cut.bin", stream::iter(broken)).await.is_err());
    assert!(d.missing("cut.bin").await.unwrap());
    for _ in 0..100 {
        if server.parts.lock().unwrap().is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the unfinished upload was not cancelled");
}
