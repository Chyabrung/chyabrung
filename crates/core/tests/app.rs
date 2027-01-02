//! Integration tests for routing, extractors, middleware and the server.

use chyabrung_core::prelude::*;
use chyabrung_core::{Body, AppService};
use http::header;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn req(method: &str, uri: &str) -> Request {
    http::Request::builder().method(method).uri(uri).body(Body::empty()).unwrap()
}

async fn call(svc: &AppService, r: Request) -> (StatusCode, String, http::HeaderMap) {
    let res = svc.call(r).await;
    let status = res.status();
    let headers = res.headers().clone();
    (status, res.into_body().to_text().await.unwrap(), headers)
}

#[derive(Clone)]
struct Counter(Arc<Mutex<u32>>);

#[derive(Deserialize, Serialize, PartialEq, Debug)]
struct User {
    id: i64,
    name: String,
}

async fn show(Path(id): Path<i64>) -> Json<User> {
    Json(User { id, name: format!("user{id}") })
}

fn app() -> App {
    App::bare()
        .state(Counter(Arc::new(Mutex::new(0))))
        .routes(|route| {
            route.get("/", || async { "Hello from Chyabrung" });
            route.get("/users/{id}", show).name("users.show");
            route.post("/users", |Json(u): Json<User>| async move { (StatusCode::CREATED, Json(u)) });
            route.get("/count", |State(c): State<Counter>| async move {
                let mut g = c.0.lock().unwrap();
                *g += 1;
                g.to_string()
            });
            route.get("/link", |u: UrlFor| async move { u.url("users.show", &[("id", "9")]) });
            route.get("/files/{*path}", |Path(p): Path<String>| async move { p });
            let group_header = |req: Request, next: Next| async move {
                let mut res = next(req).await;
                res.headers_mut().insert("x-group", "v1".parse().unwrap());
                res
            };
            route.prefix("/api/v1").middleware(group_header).group(|route| {
                route.get("/ping", || async { "pong" });
                route.prefix("/admin").group(|route| {
                    route.get("/stats", || async { "stats" });
                });
            });
            route.get("/fail", || async { Err::<String, _>(Error::forbidden("nope")) });
            route.get("/redirect", || async { Redirect::to("/") });
        })
}

#[tokio::test]
async fn basic_routing() {
    let svc = app().into_service().unwrap();
    let (s, b, _) = call(&svc, req("GET", "/")).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b, "Hello from Chyabrung");

    let (s, b, _) = call(&svc, req("GET", "/users/42")).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(serde_json::from_str::<User>(&b).unwrap(), User { id: 42, name: "user42".into() });

    let (s, _, _) = call(&svc, req("GET", "/users/abc")).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let (_, b, _) = call(&svc, req("GET", "/files/a/b/c.txt")).await;
    assert_eq!(b, "a/b/c.txt");
}

#[tokio::test]
async fn not_found_and_method_not_allowed() {
    let svc = app().into_service().unwrap();
    let (s, b, _) = call(&svc, req("GET", "/nope")).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert!(b.contains("\"code\":\"not_found\""));

    let (s, _, h) = call(&svc, req("DELETE", "/users/1")).await;
    assert_eq!(s, StatusCode::METHOD_NOT_ALLOWED);
    assert!(h[header::ALLOW].to_str().unwrap().contains("GET"));

    let (s, b, _) = call(&svc, req("HEAD", "/")).await;
    assert_eq!(s, StatusCode::OK);
    assert!(b.is_empty());

    let (s, _, h) = call(&svc, req("OPTIONS", "/users/1")).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(h.contains_key(header::ALLOW));

    let (s, _, h) = call(&svc, req("GET", "/users/1/")).await;
    assert_eq!(s, StatusCode::PERMANENT_REDIRECT);
    assert_eq!(h[header::LOCATION], "/users/1");
}

#[tokio::test]
async fn groups_and_group_middleware() {
    let svc = app().into_service().unwrap();
    let (s, b, h) = call(&svc, req("GET", "/api/v1/ping")).await;
    assert_eq!((s, b.as_str()), (StatusCode::OK, "pong"));
    assert_eq!(h["x-group"], "v1");
    let (_, b, h) = call(&svc, req("GET", "/api/v1/admin/stats")).await;
    assert_eq!(b, "stats");
    assert_eq!(h["x-group"], "v1");
    let (_, _, h) = call(&svc, req("GET", "/")).await;
    assert!(!h.contains_key("x-group"));
}

#[tokio::test]
async fn json_body_state_and_named_routes() {
    let svc = app().into_service().unwrap();
    let r = http::Request::builder()
        .method("POST")
        .uri("/users")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"id":1,"name":"Ann"}"#))
        .unwrap();
    let (s, b, _) = call(&svc, r).await;
    assert_eq!(s, StatusCode::CREATED);
    assert!(b.contains("Ann"));

    call(&svc, req("GET", "/count")).await;
    let (_, b, _) = call(&svc, req("GET", "/count")).await;
    assert_eq!(b, "2");

    let (_, b, _) = call(&svc, req("GET", "/link")).await;
    assert_eq!(b, "/users/9");
    assert_eq!(svc.url_for("users.show", &[("id", "1")]).unwrap(), "/users/1");
}

#[tokio::test]
async fn errors_and_redirects() {
    let svc = app().into_service().unwrap();
    let (s, b, _) = call(&svc, req("GET", "/fail")).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert!(b.contains("nope"));
    let (s, _, h) = call(&svc, req("GET", "/redirect")).await;
    assert_eq!(s, StatusCode::SEE_OTHER);
    assert_eq!(h[header::LOCATION], "/");

    let mut r = req("GET", "/missing");
    r.headers_mut().insert(header::ACCEPT, "text/html".parse().unwrap());
    let (s, b, h) = call(&svc, r).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert!(h[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/html"));
    assert!(b.contains("<!doctype html>"));
}

#[tokio::test]
async fn middleware_order_and_builtins() {
    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let (l1, l2) = (log.clone(), log.clone());
    let svc = App::bare()
        .middleware(request_id())
        .middleware(move |req: Request, next: Next| {
            let l = l1.clone();
            async move {
                l.lock().unwrap().push("outer-in".into());
                let res = next(req).await;
                l.lock().unwrap().push("outer-out".into());
                res
            }
        })
        .middleware(move |req: Request, next: Next| {
            let l = l2.clone();
            async move {
                l.lock().unwrap().push("inner".into());
                next(req).await
            }
        })
        .middleware(secure_headers().hsts(31536000))
        .middleware(cors().allow_origin("https://ok.dev"))
        .routes(|route| {
            route.get("/", || async { "x".repeat(5000) });
            route.get("/rid", |rid: chyabrung_core::middleware::RequestId| async move { rid.0 });
        })
        .into_service()
        .unwrap();

    let mut r = req("GET", "/");
    r.headers_mut().insert(header::ACCEPT_ENCODING, "gzip".parse().unwrap());
    r.headers_mut().insert(header::ORIGIN, "https://ok.dev".parse().unwrap());
    let res = svc.call(r).await;
    assert_eq!(*log.lock().unwrap(), vec!["outer-in", "inner", "outer-out"]);
    let h = res.headers();
    assert_eq!(h[header::CONTENT_ENCODING], "gzip");
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert!(h.contains_key("strict-transport-security"));
    assert_eq!(h[header::ACCESS_CONTROL_ALLOW_ORIGIN], "https://ok.dev");
    assert!(h.contains_key("x-request-id"));
    let compressed = res.into_body().to_bytes().await.unwrap();
    assert!(compressed.len() < 5000);
    let mut d = flate2::read::GzDecoder::new(&compressed[..]);
    let mut s = String::new();
    std::io::Read::read_to_string(&mut d, &mut s).unwrap();
    assert_eq!(s.len(), 5000);

    // Responses for other origins, or with no Origin at all, still vary on it.
    let mut r = req("GET", "/rid");
    r.headers_mut().insert(header::ORIGIN, "https://evil.dev".parse().unwrap());
    let res = svc.call(r).await;
    assert!(!res.headers().contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
    assert!(res.headers().get_all(header::VARY).iter().any(|v| v == "Origin"));
    let res = svc.call(req("GET", "/rid")).await;
    assert!(res.headers().get_all(header::VARY).iter().any(|v| v == "Origin"));

    let mut r = req("OPTIONS", "/");
    r.headers_mut().insert(header::ORIGIN, "https://ok.dev".parse().unwrap());
    r.headers_mut().insert(header::ACCESS_CONTROL_REQUEST_METHOD, "POST".parse().unwrap());
    let (s, _, h) = call(&svc, r).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(h.contains_key(header::ACCESS_CONTROL_ALLOW_METHODS));

    let mut r = req("GET", "/rid");
    r.headers_mut().insert("x-request-id", "abc-123".parse().unwrap());
    let (_, b, _) = call(&svc, r).await;
    assert_eq!(b, "abc-123");
}

#[tokio::test]
async fn slow_handlers_time_out() {
    let svc = App::bare()
        .middleware(timeout(Duration::from_millis(20)))
        .routes(|route| {
            route.get("/slow", || async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                "late"
            });
        })
        .into_service()
        .unwrap();
    assert_eq!(call(&svc, req("GET", "/slow")).await.0, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn static_files_and_etag() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.css"), "body{}").unwrap();
    std::fs::write(dir.path().join("index.html"), "<h1>home</h1>").unwrap();
    let svc = App::bare().static_files("/assets", dir.path()).into_service().unwrap();
    let (s, b, h) = call(&svc, req("GET", "/assets/app.css")).await;
    assert_eq!((s, b.as_str()), (StatusCode::OK, "body{}"));
    assert_eq!(h[header::CONTENT_TYPE], "text/css");
    let etag = h[header::ETAG].clone();
    let mut r = req("GET", "/assets/app.css");
    r.headers_mut().insert(header::IF_NONE_MATCH, etag);
    assert_eq!(call(&svc, r).await.0, StatusCode::NOT_MODIFIED);
    assert_eq!(call(&svc, req("GET", "/assets/../Cargo.toml")).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&svc, req("GET", "/assets")).await.1, "<h1>home</h1>");
}

fn ask(path: &str, headers: &[(header::HeaderName, &str)]) -> Request {
    let mut r = req("GET", path);
    for (name, value) in headers {
        r.headers_mut().insert(name.clone(), value.parse().unwrap());
    }
    r
}

fn unbrotli(data: &[u8]) -> String {
    let mut out = Vec::new();
    brotli::BrotliDecompress(&mut &data[..], &mut out).unwrap();
    String::from_utf8(out).unwrap()
}

#[tokio::test]
async fn pages_are_compressed_and_not_sent_twice() {
    let routes = |route: &mut Route| {
        route.get("/", || async { "x".repeat(5000) });
        route.get("/small", || async { "hi" });
        route.get("/private", || async { ([("cache-control", "no-store")], "x".repeat(5000)) });
        route.get("/raw", || async { ([("cache-control", "no-transform")], "x".repeat(5000)) });
        route.get("/own", || async { ([("etag", "\"v1\"")], "x".repeat(5000)) });
        route.post("/", || async { "done" });
    };
    let svc = App::bare().routes(routes).into_service().unwrap();
    let br = (header::ACCEPT_ENCODING, "gzip, deflate, br");

    let res = svc.call(ask("/", std::slice::from_ref(&br))).await;
    let h = res.headers().clone();
    assert_eq!((&h[header::CONTENT_ENCODING], &h[header::VARY]), (&"br".parse().unwrap(), &"accept-encoding".parse().unwrap()));
    assert_eq!(h[header::CACHE_CONTROL], "private, no-cache");
    assert_eq!(unbrotli(&res.into_body().to_bytes().await.unwrap()), "x".repeat(5000));

    // The browser has this version: nothing is sent again.
    let etag = h[header::ETAG].to_str().unwrap().to_string();
    let (status, body, h) = call(&svc, ask("/", &[br.clone(), (header::IF_NONE_MATCH, &etag)])).await;
    assert_eq!((status, body.as_str()), (StatusCode::NOT_MODIFIED, ""));
    assert!(!h.contains_key(header::CONTENT_ENCODING));
    assert_eq!(h[header::ETAG], etag);
    assert_eq!(call(&svc, ask("/", &[(header::IF_NONE_MATCH, "\"old\"")])).await.0, StatusCode::OK);

    let (_, body, h) = call(&svc, ask("/small", std::slice::from_ref(&br))).await;
    assert_eq!(body, "hi");
    assert!(h.contains_key(header::ETAG) && !h.contains_key(header::CONTENT_ENCODING));
    let h = svc.call(ask("/private", std::slice::from_ref(&br))).await.headers().clone();
    assert!(!h.contains_key(header::ETAG) && h[header::CONTENT_ENCODING] == "br");
    let h = svc.call(ask("/raw", std::slice::from_ref(&br))).await.headers().clone();
    assert!(!h.contains_key(header::CONTENT_ENCODING));
    let h = svc.call(ask("/own", std::slice::from_ref(&br))).await.headers().clone();
    assert_eq!(h[header::ETAG], "W/\"v1\"");
    assert_eq!(call(&svc, ask("/own", &[(header::IF_NONE_MATCH, "\"v1\"")])).await.0, StatusCode::NOT_MODIFIED);
    assert!(!call(&svc, req("POST", "/")).await.2.contains_key(header::ETAG));
    // HEAD has no body to make an ETag of.
    assert!(!call(&svc, req("HEAD", "/")).await.2.contains_key(header::ETAG));

    let off = App::bare().without_compression().without_etags().routes(routes).into_service().unwrap();
    let (_, body, h) = call(&off, ask("/", &[br])).await;
    assert_eq!(body.len(), 5000);
    assert!(!h.contains_key(header::ETAG) && !h.contains_key(header::CONTENT_ENCODING));
}

#[tokio::test]
async fn static_files_are_compressed_and_versioned() {
    let dir = tempfile::tempdir().unwrap();
    let css = dir.path().join("app.css");
    std::fs::write(&css, "a{color:red}".repeat(500)).unwrap();
    std::fs::write(dir.path().join("font.woff2"), "font").unwrap();
    let views = tempfile::tempdir().unwrap();
    std::fs::write(
        views.path().join("home.chy.rs"),
        "<link rel=\"stylesheet\" href=\"/assets/app.css\"><link rel=\"preload\" href=\"/assets/font.woff2\"><script src=\"/assets/none.js\"></script><a href=\"/assets/app.css\">css</a>",
    )
    .unwrap();
    let svc = App::bare()
        .views(Views::new(views.path()))
        .static_files("/assets", dir.path())
        .routes(|route| {
            route.get("/", || async { view("home", ()) });
        })
        .into_service()
        .unwrap();
    let version = |html: &str| html.split("app.css?v=").nth(1).unwrap()[..16].to_string();

    let (_, html, _) = call(&svc, req("GET", "/")).await;
    let first = version(&html);
    assert_eq!(html.matches("?v=").count(), 1, "{html}");

    for encoding in ["br", "gzip"] {
        let res = svc.call(ask(&format!("/assets/app.css?v={first}"), &[(header::ACCEPT_ENCODING, encoding)])).await;
        let h = res.headers().clone();
        assert_eq!(h[header::CONTENT_ENCODING], encoding);
        assert_eq!(h[header::CACHE_CONTROL], "public, max-age=31536000, immutable");
        let body = res.into_body().to_bytes().await.unwrap();
        assert_eq!(h[header::CONTENT_LENGTH], body.len().to_string());
        assert!(body.len() < 200);
    }
    let (_, body, h) = call(&svc, req("GET", "/assets/app.css")).await;
    assert_eq!((body.len(), &h[header::VARY]), (6000, &"accept-encoding".parse().unwrap()));
    assert_eq!(h[header::CACHE_CONTROL], "public, max-age=3600");

    // A change gives a new address, and the old one is no longer kept.
    std::fs::write(&css, "b{color:blue}".repeat(500)).unwrap();
    let (_, html, _) = call(&svc, req("GET", "/")).await;
    assert_ne!(version(&html), first);
    let res = svc.call(ask(&format!("/assets/app.css?v={first}"), &[(header::ACCEPT_ENCODING, "br")])).await;
    assert_eq!(res.headers()[header::CACHE_CONTROL], "no-cache");
    assert!(unbrotli(&res.into_body().to_bytes().await.unwrap()).starts_with("b{color:blue}"));
}

#[tokio::test]
async fn route_conflicts_are_reported() {
    let err = App::bare()
        .routes(|route| {
            route.get("/a", || async { "1" });
            route.get("/a", || async { "2" });
        })
        .into_service()
        .err()
        .unwrap();
    assert!(err.message().contains("Duplicate route"));
}

#[tokio::test]
async fn old_parameter_syntax_gets_a_helpful_error() {
    let err = App::bare()
        .routes(|route| {
            route.get("/users/:id", || async { "x" });
        })
        .into_service()
        .err()
        .unwrap();
    assert!(err.message().contains("`{id}`"), "{}", err.message());
}

async fn tag(req: Request, next: Next) -> Response {
    let mut res = next(req).await;
    res.headers_mut().insert("x-tag", "yes".parse().unwrap());
    res
}

#[tokio::test]
async fn route_middleware_and_named_groups() {
    let svc = App::bare()
        .routes(|route| {
            route.get("/open", || async { "open" });
            route.get("/tagged", || async { "tagged" }).middleware(tag).name("tagged");
            route.prefix("/admin").name("admin.").middleware(tag).group(|route| {
                route.get("/", || async { "dash" }).name("dashboard");
                route.get("/users/{id}", |Path(id): Path<u32>| async move { id.to_string() }).name("users.show");
            });
        })
        .into_service()
        .unwrap();
    let (_, b, h) = call(&svc, req("GET", "/tagged")).await;
    assert_eq!((b.as_str(), h["x-tag"].to_str().unwrap()), ("tagged", "yes"));
    let (_, _, h) = call(&svc, req("GET", "/open")).await;
    assert!(!h.contains_key("x-tag"));
    let (_, b, h) = call(&svc, req("GET", "/admin")).await;
    assert_eq!((b.as_str(), h["x-tag"].to_str().unwrap()), ("dash", "yes"));
    assert_eq!(svc.url_for("admin.dashboard", &[]).unwrap(), "/admin");
    assert_eq!(svc.url_for("admin.users.show", &[("id", "3")]).unwrap(), "/admin/users/3");
    assert_eq!(svc.url_for("tagged", &[]).unwrap(), "/tagged");
}

#[tokio::test]
async fn real_server_http1_and_graceful_shutdown() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let svc = App::bare()
        .routes(|route| {
            route.get("/", || async { "hi" });
        })
        .into_service()
        .unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(chyabrung_core::serve(listener, svc, async {
        let _ = rx.await;
    }));

    // Plain HTTP/1.1
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").await.unwrap();
    let mut buf = String::new();
    s.read_to_string(&mut buf).await.unwrap();
    assert!(buf.starts_with("HTTP/1.1 200 OK"));
    assert!(buf.ends_with("hi"));

    tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), server).await.unwrap().unwrap().unwrap();
}

#[tokio::test]
async fn real_server_http2_cleartext() {
    use http_body_util::{BodyExt, Empty};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let svc = App::bare()
        .routes(|route| {
            route.get("/", |req: Request| async move { format!("{:?}", req.version()) });
        })
        .into_service()
        .unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(chyabrung_core::serve(listener, svc, async {
        let _ = rx.await;
    }));
    let stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let (mut sender, conn) = hyper::client::conn::http2::handshake(
        hyper_util::rt::TokioExecutor::new(),
        hyper_util::rt::TokioIo::new(stream),
    )
    .await
    .unwrap();
    tokio::spawn(conn);
    let req = http::Request::builder().uri(format!("http://{addr}/")).body(Empty::<bytes::Bytes>::new()).unwrap();
    let res = sender.send_request(req).await.unwrap();
    assert_eq!(res.version(), http::Version::HTTP_2);
    let body = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body[..], b"HTTP/2.0");
    tx.send(()).unwrap();
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn slow_clients_are_disconnected() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let svc = App::bare()
        .header_read_timeout(std::time::Duration::from_millis(300))
        .routes(|route| {
            route.get("/", || async { "hi" });
        })
        .into_service()
        .unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(chyabrung_core::serve(listener, svc, async {
        let _ = rx.await;
    }));

    // Send half a request and stall: the server must hang up on its own.
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n").await.unwrap();
    let mut buf = Vec::new();
    let read = tokio::time::timeout(std::time::Duration::from_secs(5), s.read_to_end(&mut buf)).await;
    assert!(read.is_ok(), "server kept a stalled connection open");

    let _ = tx.send(());
    let _ = server.await;
}

/// A connection that never says which protocol it speaks must not keep its
/// place forever: a few thousand of them would fill `max_connections`.
#[tokio::test]
async fn silent_clients_are_disconnected() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let svc = App::bare()
        .header_read_timeout(std::time::Duration::from_millis(300))
        .routes(|route| {
            route.get("/", || async { "hi" });
        })
        .into_service()
        .unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(chyabrung_core::serve(listener, svc, async {
        let _ = rx.await;
    }));

    // Nothing at all, and the first bytes of an HTTP/2 connection.
    for start in [&b""[..], b"PRI * HT"] {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        s.write_all(start).await.unwrap();
        let mut buf = Vec::new();
        let read = tokio::time::timeout(std::time::Duration::from_secs(5), s.read_to_end(&mut buf)).await;
        assert!(read.is_ok(), "server kept a silent connection open after {start:?}");
    }

    let _ = tx.send(());
    let _ = server.await;
}

/// Asking for something large and not reading it must not keep a place either.
#[tokio::test]
async fn clients_that_do_not_read_are_disconnected() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let svc = App::bare()
        .max_connections(1)
        .write_timeout(std::time::Duration::from_millis(500))
        .routes(|route| {
            // In pieces: Windows takes one large write at once, however slow the client is.
            route.get("/large", || async {
                let piece = bytes::Bytes::from(vec![1u8; 64 * 1024]);
                let pieces = futures_util::stream::iter((0..800).map(move |_| Ok::<_, std::io::Error>(piece.clone())));
                Body::from_stream(pieces).into_response()
            });
            route.get("/", || async { "hi" });
        })
        .into_service()
        .unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(chyabrung_core::serve(listener, svc, async {
        let _ = rx.await;
    }));
    let ask = |path: &'static str| async move {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        s.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
        s
    };

    // Slow, but it goes on: everything arrives.
    let mut slow = ask("/large").await;
    let (mut part, mut total) = (vec![0u8; 8 * 1024 * 1024], 0);
    loop {
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        match slow.read(&mut part).await.unwrap() {
            0 => break,
            n => total += n,
        }
    }
    assert!(total >= 50 * 1024 * 1024, "only {total} bytes");

    let _stalled = ask("/large").await;
    let mut next = ask("/").await;
    let mut answer = String::new();
    let read = tokio::time::timeout(std::time::Duration::from_secs(5), next.read_to_string(&mut answer)).await;
    assert!(read.is_ok() && answer.ends_with("hi"), "the client that does not read keeps the only place");

    let _ = tx.send(());
    let _ = server.await;
}

async fn audit(req: Request, next: Next) -> Response {
    next(req).await
}

#[test]
fn route_table_lists_names_and_middleware() {
    let app = App::bare()
        .middleware(cors())
        .routes(|route| {
            route.get("/", || async { "home" }).name("home");
            route.prefix("/admin").middleware(audit).group(|route| {
                route.get("/stats", || async { "s" }).name("admin.stats");
            });
        });
    let rows = app.route_table();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].method, "GET");
    assert_eq!(rows[0].path, "/");
    assert_eq!(rows[0].name.as_deref(), Some("home"));
    assert_eq!(rows[0].middleware, vec!["cors".to_string()]);
    assert_eq!(rows[1].path, "/admin/stats");
    assert_eq!(rows[1].name.as_deref(), Some("admin.stats"));
    assert_eq!(rows[1].middleware, vec!["cors".to_string(), "audit".to_string()]);
}

async fn about() -> &'static str {
    "about"
}

#[test]
fn route_table_names_the_handlers() {
    let rows = App::bare()
        .routes(|route| {
            route.get("/about", about);
            route.view("/terms", "pages.terms");
            route.get("/closure", || async { "x" });
        })
        .route_table();
    let names: Vec<_> = rows.iter().map(|r| r.handler.as_deref()).collect();
    assert_eq!(names, [Some("app::about"), Some("view:pages.terms"), None]);
}

#[tokio::test]
async fn cors_on_a_group_or_route_answers_preflights() {
    let locked = |_: Request, _: Next| async { StatusCode::UNAUTHORIZED };
    let svc = App::bare()
        .routes(|route| {
            route.prefix("/api").middleware(locked).middleware(cors().allow_origin("https://ok.dev")).group(|route| {
                route.put("/posts/{id}", || async { "saved" });
                route.get("/closed", || async { "closed" }).without_middleware::<chyabrung_core::middleware::Cors>();
            });
            route.post("/one", || async { "one" }).middleware(cors().allow_origin("https://ok.dev"));
            route.get("/one", || async { "page" });
            route.get("/page", || async { "page" });
        })
        .into_service()
        .unwrap();
    let preflight = |uri: &str, method: &str, origin: &str| {
        let mut r = req("OPTIONS", uri);
        r.headers_mut().insert(header::ORIGIN, origin.parse().unwrap());
        r.headers_mut().insert(header::ACCESS_CONTROL_REQUEST_METHOD, method.parse().unwrap());
        r
    };
    let allowed = |uri: &'static str, method: &'static str, origin: &'static str| {
        let r = preflight(uri, method, origin);
        let svc = &svc;
        async move {
            let (status, _, h) = call(svc, r).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{method} {uri}");
            h.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        }
    };
    assert!(allowed("/api/posts/1", "PUT", "https://ok.dev").await);
    assert!(!allowed("/api/posts/1", "PUT", "https://evil.dev").await);
    assert!(!allowed("/api/closed", "GET", "https://ok.dev").await);
    assert!(allowed("/one", "POST", "https://ok.dev").await);
    assert!(!allowed("/one", "GET", "https://ok.dev").await);
    assert!(!allowed("/page", "GET", "https://ok.dev").await);
}

#[tokio::test]
async fn a_panic_answers_with_500() {
    async fn broken() -> &'static str {
        panic!("secret detail")
    }
    let faulty = |req: Request, next: Next| async move {
        assert!(req.uri().path() != "/middleware", "broken middleware");
        next(req).await
    };
    let svc = App::bare()
        .middleware(faulty)
        .routes(|route| {
            route.get("/handler", broken);
            route.get("/middleware", || async { "never" });
            route.get("/ok", || async { "ok" });
        })
        .into_service()
        .unwrap();
    assert_eq!(call(&svc, req("GET", "/handler")).await.0, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(call(&svc, req("GET", "/middleware")).await.0, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(call(&svc, req("GET", "/ok")).await.0, StatusCode::OK);
}

#[tokio::test]
async fn slash_redirects_stay_on_the_site() {
    let svc = App::bare()
        .routes(|route| {
            route.get("/{*path}", || async { "page" });
            route.get("/about", || async { "about" });
        })
        .into_service()
        .unwrap();
    for path in ["//evil.example/", "/\\evil.example/", "///evil.example/"] {
        let Ok(uri) = path.parse::<http::Uri>() else { continue };
        let mut r = req("GET", "/");
        *r.uri_mut() = uri;
        let (_, _, h) = call(&svc, r).await;
        let to = h.get(header::LOCATION).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
        assert!(!to.starts_with("//") && !to.starts_with("/\\"), "{path} redirects to {to}");
    }
}

#[tokio::test]
async fn a_stalled_body_does_not_hold_the_connection() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let svc = App::bare()
        .body_read_timeout(Duration::from_millis(300))
        .routes(|route| {
            route.post("/", |body: String| async move { body });
        })
        .into_service()
        .unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(chyabrung_core::serve(listener, svc, async {
        let _ = rx.await;
    }));

    // Slow, but it keeps coming: longer in all than the timeout.
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    s.write_all(b"POST / HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Length: 5\r\n\r\n").await.unwrap();
    for b in b"hello" {
        tokio::time::sleep(Duration::from_millis(100)).await;
        s.write_all(&[*b]).await.unwrap();
    }
    let mut text = String::new();
    s.read_to_string(&mut text).await.unwrap();
    assert!(text.starts_with("HTTP/1.1 200") && text.ends_with("hello"), "{text}");

    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    s.write_all(b"POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\nhe").await.unwrap();
    let mut first = [0u8; 12];
    tokio::time::timeout(Duration::from_secs(5), s.read_exact(&mut first)).await.expect("the server waited for a stalled body").unwrap();
    assert_eq!(&first[9..12], b"408");

    let _ = tx.send(());
    let _ = server.await;
}

#[tokio::test]
async fn files_are_served_in_parts() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.mp4"), "0123456789").unwrap();
    let svc = App::bare().static_files("/v", dir.path()).into_service().unwrap();
    for (range, status, body, says) in [
        ("bytes=2-4", 206, "234", "bytes 2-4/10"),
        ("bytes=7-", 206, "789", "bytes 7-9/10"),
        ("bytes=-3", 206, "789", "bytes 7-9/10"),
        ("bytes=8-99", 206, "89", "bytes 8-9/10"),
        ("bytes=10-", 416, "", "bytes */10"),
        ("bytes=0-1,4-5", 200, "0123456789", ""),
        ("lines=1-2", 200, "0123456789", ""),
    ] {
        let (s, b, h) = call(&svc, ask("/v/a.mp4", &[(header::RANGE, range)])).await;
        let got = h.get(header::CONTENT_RANGE).map(|v| v.to_str().unwrap()).unwrap_or_default();
        assert_eq!((s.as_u16(), b.as_str(), got), (status, body, says), "{range}");
    }
}

#[tokio::test]
async fn a_request_without_a_path_is_not_found() {
    // `CONNECT example.com:443`, as sent by scanners looking for open proxies.
    let svc = App::bare().routes(|route| {
        route.get("/", || async { "home" });
    });
    let req = http::Request::builder().method("CONNECT").uri("example.com:443").body(Body::empty()).unwrap();
    assert_eq!(svc.into_service().unwrap().call(req).await.status(), StatusCode::NOT_FOUND);
}
