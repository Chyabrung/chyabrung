//! Integration tests for routing, extractors, middleware and the server.

use chyabrung_core::prelude::*;
use chyabrung_core::{Body, AppService};
use futures_util::{SinkExt, StreamExt};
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
            route.get("/", || async { "Hello from Chyabrung 🥁" });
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
    assert_eq!(b, "Hello from Chyabrung 🥁");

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
        .middleware(compression())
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
async fn rate_limit_and_timeout() {
    let svc = App::bare()
        .middleware(rate_limit(2, Duration::from_secs(60)))
        .routes(|route| {
            route.get("/", || async { "ok" });
        })
        .into_service()
        .unwrap();
    assert_eq!(call(&svc, req("GET", "/")).await.0, StatusCode::OK);
    assert_eq!(call(&svc, req("GET", "/")).await.0, StatusCode::OK);
    let (s, _, h) = call(&svc, req("GET", "/")).await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
    assert!(h.contains_key(header::RETRY_AFTER));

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
    assert_eq!(call(&svc, req("GET", "/slow")).await.0, StatusCode::REQUEST_TIMEOUT);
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
async fn real_server_http1_websocket_and_graceful_shutdown() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let svc = App::bare()
        .routes(|route| {
            route.get("/", || async { "hi" });
            route.get("/ws", |ws: WebSocketUpgrade| async move {
                ws.on_upgrade(|mut socket| async move {
                    while let Some(Ok(msg)) = socket.recv().await {
                        if let chyabrung_core::ws::Message::Text(t) = msg {
                            if socket.send_text(format!("echo:{t}")).await.is_err() {
                                break;
                            }
                        }
                    }
                })
            });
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

    // WebSocket echo
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws")).await.unwrap();
    ws.send(tokio_tungstenite::tungstenite::Message::Text("ping".into())).await.unwrap();
    let reply = ws.next().await.unwrap().unwrap();
    assert_eq!(reply.into_text().unwrap(), "echo:ping");
    drop(ws);

    // A page on another site may not open the socket (cookies would be sent).
    let upgrade = |origin: &str| {
        format!(
            "GET /ws HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nOrigin: {origin}\r\n\r\n",
            addr.port()
        )
    };
    for (origin, status) in [("https://evil.example", "403"), ("http://127.0.0.1:5173", "101")] {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        s.write_all(upgrade(origin).as_bytes()).await.unwrap();
        let mut head = [0u8; 12];
        s.read_exact(&mut head).await.unwrap();
        assert_eq!(&head[9..12], status.as_bytes(), "Origin {origin}");
    }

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
