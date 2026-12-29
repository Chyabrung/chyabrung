use chyabrung_core::{App, AppService, Body, Error};
use chyabrung_ui::*;
use leptos::prelude::*;
use chyabrung_ui::{server_fn, ServerFnError};
use std::sync::Arc;

fn layout(children: AnyView) -> AnyView {
    view! { <div class="shell"><nav>"nav"</nav>{children}</div> }.into_any()
}

fn pages() -> Pages {
    Pages::new()
        .layout("", Arc::new(layout))
        .loading("slow", Arc::new(|| view! { <p>"Loading..."</p> }.into_any()))
        .error("", Arc::new(|e: PageError| view! { <h1>"Oops " {e.status}</h1> }.into_any()))
        .not_found(Arc::new(|| view! { <h1>"Nothing here"</h1> }.into_any()))
        .page(PageDef {
            path: "/",
            dirs: &[""],
            kind: PageFn::Sync(Arc::new(|cx: PageContext| {
                cx.title("Home");
                let (count, _) = signal(3);
                view! { <h1>"Hello " {move || count.get()}</h1> }.into_any()
            })),
            static_params: None,
        })
        .page(PageDef {
            path: "/users/{id}",
            dirs: &["", "users", "users/[id]"],
            kind: PageFn::Async(Arc::new(|cx: PageContext| {
                Box::pin(async move {
                    let id: i64 = cx.params()?;
                    if id == 0 {
                        return Err(Error::not_found("no user 0"));
                    }
                    Ok(view! { <p>"user " {id}</p> }.into_any())
                })
            })),
            static_params: Some(Arc::new(|| vec![vec![("id", "1".to_string())], vec![("id", "2".to_string())]])),
        })
        .page(PageDef {
            path: "/slow",
            dirs: &["", "slow"],
            kind: PageFn::Async(Arc::new(|_cx| {
                Box::pin(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                    Ok(view! { <p>"done"</p> }.into_any())
                })
            })),
            static_params: None,
        })
        .page(PageDef {
            path: "/slow/{ms}",
            dirs: &["", "slow"],
            kind: PageFn::Async(Arc::new(|cx: PageContext| {
                Box::pin(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(cx.params()?)).await;
                    cx.title("A & B");
                    let state: Option<u8> = chyabrung_core::extract::current_state();
                    assert_eq!(state, Some(7), "the app is reachable while streaming");
                    Err(Error::not_found("gone"))
                })
            })),
            static_params: None,
        })
}

fn svc() -> AppService {
    App::bare().state(7u8).pages(pages()).into_service().unwrap()
}

async fn get(svc: &AppService, path: &str) -> (u16, String) {
    let req = http::Request::builder().uri(path).header("accept", "text/html").body(Body::empty()).unwrap();
    let res = svc.call(req).await;
    (res.status().as_u16(), res.into_body().to_text().await.unwrap())
}

#[tokio::test]
async fn sync_page_with_layout_and_title() {
    let (status, html) = get(&svc(), "/").await;
    assert_eq!(status, 200);
    assert!(html.starts_with("<!doctype html>"));
    assert!(html.contains("<title>Home</title>"));
    assert!(html.contains("<nav>nav</nav>"));
    assert!(html.contains("Hello "));
    assert!(html.contains('3'));
}

#[tokio::test]
async fn async_page_and_error_page() {
    let s = svc();
    let (status, html) = get(&s, "/users/7").await;
    assert_eq!(status, 200);
    assert!(html.contains("user "));
    assert!(html.contains('7'));
    let (status, html) = get(&s, "/users/0").await;
    assert_eq!(status, 404);
    assert!(html.contains("Oops "));
    assert!(html.contains("<nav>nav</nav>"));
}

#[tokio::test]
async fn streaming_loading() {
    let (status, html) = get(&svc(), "/slow").await;
    assert_eq!(status, 200);
    let loading = html.find("Loading...").unwrap();
    let done = html.find("done").unwrap();
    assert!(loading < done);
    assert!(html.contains("chy-suspense"));
    assert!(html.ends_with("</html>"));
}

#[tokio::test]
async fn failing_pages_with_a_loading_view_use_error_rs() {
    let s = svc();
    let (status, html) = get(&s, "/slow/0").await;
    assert_eq!(status, 404, "an error before streaming starts keeps its status");
    assert!(html.contains("Oops ") && !html.contains("Loading..."), "{html}");
    let (status, html) = get(&s, "/slow/150").await;
    assert_eq!(status, 200);
    assert!(html.contains("Loading...") && html.contains("Oops "), "{html}");
    assert!(html.contains("data-title=\"A &amp; B\""), "{html}");
}

#[tokio::test]
async fn navigation_script_and_slots() {
    let s = svc();
    let (_, html) = get(&s, "/").await;
    assert!(html.contains("<!--chy:slot body--><div class=\"shell\">"), "{html}");
    assert!(html.contains("<!--chy:slot /--><h1>Hello "), "{html}");
    assert_eq!(html.matches("<!--chy:end-->").count(), 2);
    assert!(html.contains("src=\"/_chy/app.js?v=") && html.contains(" data-nav"), "{html}");
    let (status, js) = get(&s, "/_chy/app.js").await;
    assert_eq!(status, 200);
    assert!(js.contains("startIslands"));

    let s = App::bare().pages(pages().document(Document::new().navigation(false))).into_service().unwrap();
    assert!(!get(&s, "/").await.1.contains("/_chy/app.js"));
}

#[tokio::test]
async fn navigation_gets_redirects_in_a_header() {
    let s = App::bare()
        .pages(pages())
        .routes(|r| {
            r.get("/out", || async { chyabrung_core::Redirect::to("https://example.com/") });
        })
        .into_service()
        .unwrap();
    let req = |nav: bool| {
        let mut b = http::Request::builder().uri("/out");
        if nav {
            b = b.header("x-chy-nav", "1");
        }
        b.body(Body::empty()).unwrap()
    };
    let res = s.call(req(true)).await;
    assert_eq!(res.status().as_u16(), 204);
    assert_eq!(res.headers()["x-chy-location"], "https://example.com/");
    assert_eq!(s.call(req(false)).await.status().as_u16(), 303);
}

#[tokio::test]
async fn not_found_page() {
    let (status, html) = get(&svc(), "/missing").await;
    assert_eq!(status, 404);
    assert!(html.contains("Nothing here"));
}

#[tokio::test]
async fn static_export() {
    let p = pages();
    let paths = p.static_paths();
    assert_eq!(paths, vec!["/", "/users/1", "/users/2", "/slow"]);
    let s = App::bare().pages(p).into_service().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let files = ssg::export(&s, &paths, dir.path()).await.unwrap();
    assert_eq!(files.len(), 4);
    let html = std::fs::read_to_string(dir.path().join("users").join("2").join("index.html")).unwrap();
    assert!(html.contains("user "));
    assert!(dir.path().join("_chy").join("app.js").is_file());
}

// A hand-registered server function (what `#[server]` generates).
fn add_handler(body: bytes::Bytes) -> server_fn::HandlerFuture {
    Box::pin(async move {
        #[derive(serde::Deserialize)]
        struct Args {
            a: i32,
            b: i32,
        }
        let args: Args = server_fn::decode_args(&body)?;
        let greeting: String = server_fn::state::<String>()?;
        let out: Result<String, ServerFnError> = if args.a < 0 {
            Err(ServerFnError::with_status(422, "negative"))
        } else {
            Ok(format!("{greeting} {}", args.a + args.b))
        };
        server_fn::encode_result(out)
    })
}
inventory::submit! { server_fn::ServerFnEntry::new("test_add", add_handler) }

#[tokio::test]
async fn server_functions() {
    assert!(server_fn::registered().contains(&"test_add"));
    let s = App::bare().state("sum".to_string()).server_functions().into_service().unwrap();
    let call = |body: &'static str| {
        http::Request::builder()
            .method("POST")
            .uri("/_chy/fn/test_add")
            .header("content-type", "application/json")
            .body(Body::from(body))
            .unwrap()
    };
    // A cross-site "simple" request (no JSON content type) is refused.
    let plain = http::Request::builder()
        .method("POST")
        .uri("/_chy/fn/test_add")
        .header("content-type", "text/plain")
        .body(Body::from(r#"{"a":2,"b":3}"#))
        .unwrap();
    assert_eq!(s.call(plain).await.status().as_u16(), 415);
    let res = s.call(call(r#"{"a":2,"b":3}"#)).await;
    assert_eq!(res.status().as_u16(), 200);
    assert_eq!(res.into_body().to_text().await.unwrap(), "\"sum 5\"");
    let res = s.call(call(r#"{"a":-1,"b":3}"#)).await;
    assert_eq!(res.status().as_u16(), 422);
    let res = s.call(call("not json")).await;
    assert_eq!(res.status().as_u16(), 400);
}
