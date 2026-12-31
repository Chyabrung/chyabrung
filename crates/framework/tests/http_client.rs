use chyabrung::http::client::{self, Attachment, Backoff, Client, Error, PendingRequest, Request};
use chyabrung::prelude::*;
use chyabrung::serde_json::Value;
use chyabrung::stream::{self, StreamExt, TryStreamExt};
use chyabrung::{task, UploadedFile};
use chyabrung_testing::TestClient;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

// ---- a real server --------------------------------------------------------------------

/// Serve an app on a free port and return its address.
async fn serve(app: App) -> String {
    let listener = chyabrung::tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let service = app.into_service().unwrap();
    chyabrung::tokio::spawn(chyabrung::serve(listener, service, std::future::pending()));
    url
}

/// What arrived: method, URL, headers and body.
async fn echo(req: chyabrung::Request) -> Json<Value> {
    let (parts, body) = req.into_parts();
    let headers: chyabrung::serde_json::Map<String, Value> =
        parts.headers.iter().map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("?").into())).collect();
    let body = body.to_bytes().await.unwrap();
    Json(json!({ "method": parts.method.as_str(), "url": parts.uri.to_string(), "headers": headers, "body": String::from_utf8_lossy(&body) }))
}

async fn uploads(mut form: Multipart) -> Result<Json<Value>> {
    let mut fields = Vec::new();
    while let Some(field) = form.next_field().await? {
        let (name, file, kind) = (field.name().map(String::from), field.file_name().map(String::from), field.content_type());
        fields.push(json!([name, file, kind, field.text().await?]));
    }
    Ok(Json(json!(fields)))
}

fn echo_app() -> App {
    App::bare().routes(|route| {
        route.get("/echo", echo);
        route.post("/echo", echo);
        route.put("/echo", echo);
        route.patch("/echo", echo);
        route.delete("/echo", echo);
        route.get("/users/{name}", |Path(name): Path<String>| async move { name });
        route.post("/uploads", uploads);
        route.get("/old", || async { Redirect::to("/echo?moved=1") });
        route.get("/missing", || async { (StatusCode::NOT_FOUND, "no such thing") });
        route.get("/slow", || async {
            chyabrung::tokio::time::sleep(20.seconds()).await;
            "late"
        });
        route.get("/events", || async {
            Sse::channel(|sender| async move {
                for word in ["Hel", "lo"] {
                    sender.send(json!({ "text": word }).to_string()).await?;
                    chyabrung::tokio::time::sleep(600.milliseconds()).await;
                }
                sender.send("[DONE]").await
            })
        });
        route.get("/stalls", || async {
            Sse::channel(|sender| async move {
                sender.send("first").await?;
                std::future::pending().await
            })
        });
    })
}

#[chyabrung::test]
async fn sends_and_reads() {
    let url = serve(echo_app()).await;
    let r = client::get(format!("{url}/echo?a=1")).query([("b", "x y")]).query(json!({ "c": 2, "none": null })).await.unwrap();
    assert!(r.status() == 200 && r.successful() && !r.failed() && !r.redirect());
    assert_eq!(r.header("content-type"), Some("application/json"));
    let got: Value = r.json().unwrap();
    assert_eq!(got["url"], "/echo?a=1&b=x+y&c=2");
    assert!(got["headers"]["user-agent"].as_str().unwrap().starts_with("Chyabrung/"));

    let got: Value = client::post(format!("{url}/echo")).json(json!({ "n": 1 })).token("abc").accept_json().await.unwrap().json().unwrap();
    assert_eq!(got["body"], r#"{"n":1}"#);
    assert_eq!(got["headers"]["content-type"], "application/json");
    assert_eq!(got["headers"]["authorization"], "Bearer abc");
    assert_eq!(got["headers"]["accept"], "application/json");

    let request = client::put(format!("{url}/echo")).form([("a", "1&2")]).form([("b", "é")]).basic_auth("ann", "pw");
    let got: Value = request.await.unwrap().json().unwrap();
    assert_eq!(got["body"], "a=1%262&b=%C3%A9");
    assert_eq!(got["headers"]["authorization"], "Basic YW5uOnB3");

    let request = client::patch(format!("{url}/echo")).body("hi", "text/plain").headers([("x-a", "1"), ("x-b", "2")]).header("X-A", 3);
    let got: Value = request.await.unwrap().json().unwrap();
    assert_eq!((&got["method"], &got["body"]), (&json!("PATCH"), &json!("hi")));
    assert_eq!((&got["headers"]["x-a"], &got["headers"]["x-b"]), (&json!("3"), &json!("2")));

    assert_eq!(client::delete(format!("{url}/echo")).await.unwrap().json::<Value>().unwrap()["method"], "DELETE");
    let head = client::head(format!("{url}/echo")).await.unwrap();
    assert!(head.successful() && head.bytes().is_empty());

    let r = client::get(format!("{url}/old")).await.unwrap();
    assert_eq!(r.url().path(), "/echo", "redirects are followed");
    let r = client::get(format!("{url}/users/{{name}}")).url_parameters([("name", "../echo?x")]).await.unwrap();
    assert_eq!(r.text(), "../echo?x", "the value stays one path segment");
}

#[chyabrung::test]
async fn sends_files() {
    let url = serve(echo_app()).await;
    let dir = tempfile::tempdir().unwrap();
    let big = "0123456789".repeat(20_000);
    std::fs::write(dir.path().join("big.txt"), &big).unwrap();

    let got: Value = client::put(format!("{url}/echo")).body_file(dir.path().join("big.txt"), "text/plain").await.unwrap().json().unwrap();
    assert_eq!(got["headers"]["content-length"], "200000", "the length is known, so not chunked");
    assert!(got["body"] == big.as_str());

    let request = client::post(format!("{url}/uploads"))
        .attach("file", Attachment::from_path(dir.path().join("big.txt")).named("q\"3.txt"))
        .attach("data", Attachment::from_data("a,b", "x.csv"))
        .attach("raw", Attachment::from_data("{}", "x.bin").mime("application/json"))
        .attach("photo", &UploadedFile::new("me.png", "png"))
        .form([("quarter", "Q3")]);
    let got: Value = request.await.unwrap().ensure_successful().unwrap().json().unwrap();
    assert_eq!(got[0], json!(["quarter", null, null, "Q3"]));
    assert_eq!(got[1], json!(["file", "q%223.txt", "text/plain", big]));
    assert_eq!(got[2], json!(["data", "x.csv", "text/csv", "a,b"]));
    assert_eq!(got[3], json!(["raw", "x.bin", "application/json", "{}"]));
    assert_eq!(got[4], json!(["photo", "me.png", "image/png", "png"]));

    let e = client::post(url).attach("f", Attachment::from_path("no/such/file")).await.unwrap_err();
    assert!(matches!(e, Error::Invalid(_)) && e.to_string().contains("Can't read the file no/such/file"), "{e}");
}

#[chyabrung::test]
async fn failures_are_told_apart() {
    let url = serve(echo_app()).await;
    let missing = format!("{url}/missing?key=secret");
    assert_eq!(client::get(&missing).await.unwrap().status(), 404, "a 404 is an answer");
    match client::get(&missing).ensure_successful().await {
        Err(Error::Status(r)) if r.status() == 404 => assert_eq!(r.text(), "no such thing"),
        other => panic!("{other:?}"),
    }
    let e = client::get(&missing).ensure_successful().await.unwrap_err();
    assert_eq!(e.to_string(), format!("{url}/missing answered 404 Not Found: no such thing"));
    let e = client::get(&missing).redact_url().ensure_successful().await.unwrap_err();
    assert_eq!(e.to_string(), format!("{url} answered 404 Not Found: no such thing"));
    assert!(!format!("{e:?}").contains("missing"));
    assert!(matches!(client::get(&missing).await.unwrap().json::<Value>(), Err(Error::Decode(_))));

    let started = Instant::now();
    let e = client::get(format!("{url}/slow")).timeout(200.milliseconds()).await.unwrap_err();
    assert!(matches!(&e, Error::Connection(c) if c.is_timeout()) && e.is_timeout(), "{e:?}");
    assert!(started.elapsed() < 5.seconds());

    let unused = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let e = client::get(format!("http://{unused}/hook/secret")).redact_url().await.unwrap_err();
    assert!(matches!(&e, Error::Connection(c) if !c.is_timeout()) && !e.to_string().contains("secret"), "{e}");

    for (request, says) in [
        (client::get("example.com/users"), "https://example.com/path"),
        (client::get("ftp://example.com"), "`ftp:` is not supported"),
        (client::get("https://example.com/{id}"), "url_parameters"),
        (client::get(&url).header("bad name", "x"), "bad name"),
        (client::get(&url).token("a\nb"), "`authorization`"),
        (client::get(&url).query("text"), "pairs"),
    ] {
        let e = request.await.unwrap_err();
        assert!(matches!(e, Error::Invalid(_)) && e.to_string().contains(says), "{e}");
    }
    let shown = format!("{:?}", client::get("https://a.test/?key=secret").token("secret").header("cookie", "secret"));
    assert!(!shown.contains("secret"), "{shown}");
}

/// Fails with 503 until the third request.
fn flaky(headers: &'static [(&'static str, &'static str)]) -> (App, Arc<AtomicUsize>) {
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    let app = App::bare().routes(move |route| {
        route.get("/", move || {
            let n = seen.fetch_add(1, Ordering::SeqCst) + 1;
            async move {
                let mut res = if n < 3 { StatusCode::SERVICE_UNAVAILABLE.into_response() } else { "ok".into_response() };
                for (k, v) in headers {
                    res.headers_mut().insert(*k, v.parse().unwrap());
                }
                res
            }
        });
    });
    (app, count)
}

#[chyabrung::test]
async fn retries_for_real() {
    let (app, _) = flaky(&[]);
    let url = serve(app).await;
    let started = Instant::now();
    assert_eq!(client::get(&url).retry(5, Backoff::exponential(50.milliseconds())).await.unwrap().text(), "ok");
    assert!(started.elapsed() >= 150.milliseconds(), "waited 50 + 100 ms");

    let (app, count) = flaky(&[("retry-after", "1")]);
    let url = serve(app).await;
    let e = client::get(&url).retry(5, 1.milliseconds()).total_timeout(900.milliseconds()).await.unwrap_err();
    assert_eq!(e.response().unwrap().status(), 503);
    assert_eq!(count.load(Ordering::SeqCst), 1, "a wait that does not fit is not started");
    let started = Instant::now();
    assert_eq!(client::get(&url).retry(2, 1.milliseconds()).await.unwrap().text(), "ok");
    assert!(started.elapsed() >= 1.seconds(), "Retry-After is respected");
}

#[chyabrung::test]
async fn streams() {
    let url = serve(echo_app()).await;
    let started = Instant::now();
    let response = client::get(format!("{url}/events")).ensure_successful().stream().await.unwrap();
    assert!(response.status() == 200 && response.header("content-type") == Some("text/event-stream"));
    let mut events = response.events();
    let mut text = String::new();
    let mut first = None;
    while let Some(event) = events.try_next().await.unwrap() {
        first.get_or_insert(started.elapsed());
        if event.data() == "[DONE]" {
            break;
        }
        text.push_str(event.json::<Value>().unwrap()["text"].as_str().unwrap());
    }
    assert_eq!(text, "Hello");
    assert!(started.elapsed() - first.unwrap() >= 200.milliseconds(), "events arrive one by one");

    // The timeout is per piece: 1200 ms in all, but never 1000 ms without data.
    let r = client::get(format!("{url}/events")).timeout(1000.milliseconds()).stream().await.unwrap();
    assert!(r.into_response().await.unwrap().text().contains("[DONE]"));
    let mut chunks = client::get(format!("{url}/stalls")).timeout(1000.milliseconds()).stream().await.unwrap().chunks();
    assert_eq!(&chunks.try_next().await.unwrap().unwrap()[..], b"data: first\n\n");
    assert!(chunks.try_next().await.unwrap_err().is_timeout());
    assert!(chunks.try_next().await.unwrap().is_none());

    let e = client::get(format!("{url}/missing")).ensure_successful().stream().await.unwrap_err();
    assert_eq!(e.response().unwrap().text(), "no such thing");
}

#[chyabrung::test]
async fn client_settings() {
    let url = serve(echo_app()).await;
    let seen = Arc::new(AtomicUsize::new(0));
    let count = seen.clone();
    let own = Client::new()
        .user_agent("shop/1.0")
        .timeout(5.seconds())
        .before_sending(|request| {
            if request.url().is_ok_and(|url| url.host_str() == Some("127.0.0.1")) {
                request.header("x-hook", "1").token("hooked")
            } else {
                request
            }
        })
        .after_response(move |response| {
            assert!(response.status().as_u16() > 0);
            count.fetch_add(1, Ordering::SeqCst);
        })
        .configure_transport(|t| t.redirect(client::reqwest::redirect::Policy::none()));
    assert!(own.get(format!("{url}/old")).await.unwrap().redirect());

    // Registered on the app, it is what `client::get` uses there.
    let target = format!("{url}/echo");
    let app = App::bare().state(own).routes(move |route| {
        route.get("/", move || {
            let target = target.clone();
            async move { Ok::<_, chyabrung::Error>(Json(client::get(target).await?.json::<Value>()?)) }
        });
    });
    let got: Value = TestClient::new(app).get("/").send().await.assert_ok().json();
    assert_eq!(got["headers"]["user-agent"], "shop/1.0");
    assert_eq!(got["headers"]["x-hook"], "1");
    assert_eq!(got["headers"]["authorization"], "Bearer hooked");
    assert_eq!(seen.load(Ordering::SeqCst), 2);

    let one = client::get(format!("{url}/old")).configure_transport(|t| t.redirect(client::reqwest::redirect::Policy::none()));
    assert_eq!(one.await.unwrap().status(), 303);
}

// ---- fakes ----------------------------------------------------------------------------

fn github() -> PendingRequest {
    client::base_url("https://api.github.com").token("t").accept_json().ensure_successful()
}

fn github_app() -> App {
    App::bare().routes(|route| {
        route.get("/me", || async {
            let user: Value = github().get("/user").query([("full", true)]).await?.json()?;
            Ok::<_, chyabrung::Error>(user["login"].as_str().unwrap_or_default().to_string())
        });
        route.get("/chat", || async {
            let mut events = client::post("https://ai.test/chat").json(json!({ "stream": true })).ensure_successful().stream().await?.events();
            Ok::<_, chyabrung::Error>(Sse::channel(|sender| async move {
                while let Some(event) = events.try_next().await? {
                    if event.data() == "[DONE]" {
                        break;
                    }
                    let part: Value = event.json()?;
                    sender.send(part["text"].as_str().unwrap_or_default()).await?;
                }
                client::get("https://ai.test/done").await?;
                Ok(())
            }))
        });
    })
}

#[chyabrung::test]
async fn fakes_what_the_app_calls() {
    let http = client::fake().with("api.github.com/*", json!({ "login": "octocat" }));
    let app = TestClient::new(github_app());
    app.get("/me").send().await.assert_ok().assert_see("octocat");
    http.assert_sent(|request| {
        request.method() == Method::GET && request.url() == "https://api.github.com/user?full=true" && request.has_header("authorization", "Bearer t")
    });
    http.assert_not_sent(|request| request.url().contains("/posts"));
    http.assert_sent_count(1);

    let http = client::fake().with("api.github.com/*", client::response().status(500).body("down"));
    app.get("/me").send().await.assert_status(500);
    let [(request, response)] = http.recorded().try_into().unwrap();
    assert_eq!((request.header("accept"), response.status().as_u16()), (Some("application/json"), 500));
}

#[chyabrung::test]
async fn fakes_streams() {
    let http = client::fake().with(
        "ai.test/chat",
        client::response().header("content-type", "text/event-stream").body("data: {\"text\":\"Hel\"}\n\ndata: {\"text\":\"lo\"}\n\ndata: [DONE]\n\n"),
    );
    TestClient::new(github_app()).get("/chat").send().await.assert_ok().assert_see("data: Hel\n\ndata: lo\n\n");
    http.assert_sent(|request| request.data()["stream"] == true);
    http.assert_sent(|request| request.url() == "https://ai.test/done");

    let _http = client::fake().with("*", "a\nb\nc");
    let chunks: Vec<_> = client::get("https://x.test").stream().await.unwrap().chunks().try_collect().await.unwrap();
    assert_eq!(chunks, ["a\n", "b\n", "c"]);
}

#[chyabrung::test]
async fn fake_answers() {
    let http = client::fake()
        .with("a.test/callback", |request: &Request| if request.has_header("authorization", "Bearer secret") { 200 } else { 401 })
        .with("a.test/down", client::failed_connection())
        .with("a.test/*", 503)
        .with("a.test/callback", "never: the first match wins");
    assert_eq!(client::get("https://a.test/callback").token("secret").await.unwrap().status(), 200);
    assert_eq!(client::get("https://a.test/callback").await.unwrap().status(), 401);
    assert!(matches!(client::get("https://a.test/down").await, Err(Error::Connection(e)) if !e.is_timeout()));
    assert_eq!(client::get("https://a.test/x").await.unwrap().status(), 503);
    let other = client::get("https://b.test").await.unwrap();
    assert!(other.status() == 200 && other.bytes().is_empty());
    http.assert_sent_count(5);
    assert_eq!(http.recorded().len(), 4, "a failed connection has no answer");
}

#[chyabrung::test]
async fn fake_sequences_and_retries_do_not_wait() {
    let sequence = || client::sequence().push(client::failed_connection()).push(503).push(json!({ "ok": true }));
    let http = client::fake().with("a.test/*", sequence()).with("b.test/*", sequence().when_empty(|_: &Request| "empty"));
    let started = Instant::now();
    let r = client::get("https://a.test/").retry(5, Backoff::exponential(1.hours())).await.unwrap();
    assert_eq!(r.json::<Value>().unwrap()["ok"], true);
    http.assert_sent_count(3);
    assert!(matches!(client::get("https://a.test/").retry(3, 1.hours()).await, Err(Error::Invalid(_))));
    http.assert_sent_count(4);

    let connection_only = client::get("https://b.test/").retry(5, 1.hours()).retry_when(|error, _attempt| matches!(error, Error::Connection(_)));
    assert_eq!(connection_only.await.unwrap_err().response().unwrap().status(), 503);
    client::get("https://b.test/").await.unwrap();
    assert_eq!(client::get("https://b.test/").await.unwrap().text(), "empty");

    let http = client::fake().with("*", client::response().status(429).header("retry-after", "3"));
    let request = client::get("https://a.test/").timeout(2.seconds());
    request.clone().retry(5, 1.seconds()).await.unwrap_err();
    http.assert_sent_count(1);
    request.clone().retry(5, 1.seconds()).total_timeout(5.seconds()).await.unwrap_err();
    http.assert_sent_count(3);
    request.retry(5, 1.seconds()).retry_when(|_, attempt| attempt < 2).total_timeout(1.hours()).await.unwrap_err();
    http.assert_sent_count(5);

    let _http = client::fake().with("*", client::response().status(503).header("retry-after", "Fri, 01 Jan 2100 00:00:00 GMT"));
    assert_eq!(client::get("https://a.test/").retry(5, 1.seconds()).await.unwrap_err().response().unwrap().status(), 503);
    assert!(started.elapsed() < 5.seconds());
}

#[chyabrung::test]
async fn inspects_requests() {
    let http = client::fake();
    http.assert_nothing_sent();
    client::post("https://a.test/users").header("x-tenant", "acme").json(json!({ "name": "Ann" })).await.unwrap();
    client::post("https://a.test/form").form([("tag", "a"), ("tag", "b"), ("name", "Ann")]).await.unwrap();
    let file = Attachment::from_data("%PDF", "q3.pdf");
    client::post("https://a.test/files").attach("report", file).form([("quarter", "Q3")]).await.unwrap();

    let sent = http.sent();
    assert_eq!(sent[0].data()["name"], "Ann");
    assert_eq!(sent[0].json::<Value>().unwrap(), json!({ "name": "Ann" }));
    assert_eq!(sent[0].body(), br#"{"name":"Ann"}"#);
    assert_eq!(sent[1].data(), &json!({ "tag": ["a", "b"], "name": "Ann" }));
    assert_eq!(sent[2].data()["quarter"], "Q3");
    assert!(sent[2].has_file("report", "q3.pdf") && !sent[2].has_file("report", "q4.pdf"));
    assert_eq!((sent[2].files()[0].mime(), sent[2].files()[0].bytes()), ("application/pdf", &b"%PDF"[..]));
    let boundary = sent[2].header("content-type").unwrap().strip_prefix("multipart/form-data; boundary=").unwrap();
    assert!(sent[2].body().starts_with(format!("--{boundary}\r\n").as_bytes()));
}

#[chyabrung::test]
async fn stray_requests() {
    let url = serve(echo_app()).await;
    let http = client::fake().with("a.test/*", 200).allow_stray_requests([format!("{url}/*")]);
    assert_eq!(client::get("https://a.test/x").await.unwrap().status(), 200);
    assert_eq!(client::get(format!("{url}/users/ann")).await.unwrap().text(), "ann", "really sent");
    assert_eq!(http.recorded()[1].1.text(), "ann");
    let e = client::get("https://b.test/").await.unwrap_err();
    assert!(matches!(e, Error::Invalid(_)) && e.to_string().contains("GET https://b.test/ has no fake answer"), "{e}");
    drop(http);
    let http = client::fake().prevent_stray_requests();
    client::get(format!("{url}/users/ann")).await.unwrap_err();
    drop(http);
    assert_eq!(client::get(format!("{url}/users/ann")).await.unwrap().text(), "ann", "dropping the fake ends it");
}

#[chyabrung::test]
async fn many_at_once_and_in_tasks() {
    let http = client::fake().with("*/orgs/*", |request: &Request| request.url().rsplit('/').next().unwrap().to_string());
    let (a, b) = task::try_join!(client::get("https://a.test/orgs/one"), client::get("https://a.test/orgs/two")).unwrap();
    assert_eq!((a.text(), b.text()), ("one".into(), "two".into()));
    let all: Vec<_> = stream::iter(["x", "y", "z"])
        .map(|org| client::get("https://a.test/orgs/{org}").url_parameters([("org", org)]).send())
        .buffered(2)
        .collect()
        .await;
    assert_eq!(all.into_iter().map(|r| r.unwrap().text().into_owned()).collect::<Vec<_>>(), ["x", "y", "z"]);
    let own = Client::new();
    task::spawn(async move { own.get("https://a.test/orgs/task").await.unwrap() }).await.unwrap();
    http.assert_sent_count(6);
}

#[chyabrung::tokio::test]
#[should_panic(expected = "mark the test with #[chyabrung::test]")]
async fn fake_outside_a_test_says_what_to_do() {
    let _ = client::fake();
}
