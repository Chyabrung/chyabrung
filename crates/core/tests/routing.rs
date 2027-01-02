//! Rules for parameters, optional parameters, versions and the order of middleware.

use chyabrung_core::prelude::*;
use chyabrung_core::{AppService, Body, MatchedPath, Request};
use http::header;

async fn send(svc: &AppService, method: &str, uri: &str, headers: &[(&str, &str)]) -> (u16, String, http::HeaderMap) {
    let mut req = Request::new(Body::empty());
    *req.method_mut() = method.parse().unwrap();
    *req.uri_mut() = uri.parse().unwrap();
    for (k, v) in headers {
        req.headers_mut().insert(k.parse::<http::HeaderName>().unwrap(), v.parse().unwrap());
    }
    let (parts, body) = svc.call(req).await.into_parts();
    let body = String::from_utf8(body.to_bytes().await.unwrap().to_vec()).unwrap();
    (parts.status.as_u16(), body, parts.headers)
}

async fn get(svc: &AppService, uri: &str) -> (u16, String) {
    let (status, body, _) = send(svc, "GET", uri, &[]).await;
    (status, body)
}

fn app(routes: impl FnOnce(&mut Route)) -> AppService {
    App::bare().routes(routes).into_service().unwrap_or_else(|e| panic!("{}", e.message()))
}

fn mistake(routes: impl FnOnce(&mut Route)) -> String {
    App::bare().routes(routes).into_service().err().unwrap().message().to_string()
}

#[tokio::test]
async fn a_refused_value_goes_to_the_next_route() {
    let svc = app(|route| {
        // The order does not matter: routes with rules are asked first.
        route.get("/users/{name}", |Path(n): Path<String>| async move { format!("name {n}") });
        route.get("/users/{id}", |Path(id): Path<u32>| async move { format!("id {id}") }).where_number("id");
        route.get("/posts/{id}", |Path(id): Path<u32>| async move { format!("post {id}") }).where_number("id");
        route.get("/{*rest}", |Path(rest): Path<String>, m: MatchedPath| async move { format!("rest {rest} {}", m.0) });
    });
    assert_eq!(get(&svc, "/users/7").await, (200, "id 7".into()));
    assert_eq!(get(&svc, "/users/ann").await, (200, "name ann".into()));
    assert_eq!(get(&svc, "/posts/7").await, (200, "post 7".into()));
    assert_eq!(get(&svc, "/posts/a1").await, (200, "rest posts/a1 /{*rest}".into()));

    let svc = app(|route| {
        route.get("/{page}/{part}", |Path((a, b)): Path<(String, String)>| async move { format!("page {a}/{b}") }).where_alpha("part");
        route.get("/posts/{id}", || async { "post" }).where_number("id");
    });
    assert_eq!(get(&svc, "/posts/new").await, (200, "page posts/new".into()));
    assert_eq!(get(&svc, "/posts/7").await, (200, "post".into()));
    assert_eq!(get(&svc, "/posts/a1").await.0, 404);
}

#[tokio::test]
async fn rules_answer_404_and_look_at_decoded_values() {
    let svc = app(|route| {
        route.get("/n/{id}", || async { "n" }).where_number("id");
        route.get("/s/{status}", || async { "s" }).where_in("status", ["open", "in progress"]);
        route.get("/p/{slug}", || async { "p" }).where_("slug", "[a-z-]+");
        route.get("/u/{id}", || async { "u" }).where_uuid("id");
        route.prefix("/g/{team}").where_number("team").group(|route| {
            route.get("/", || async { "team" });
            route.get("/x/{id}", || async { "own" }).where_alpha("id");
        });
    });
    for (uri, status) in [
        ("/n/1", 200), ("/n/x", 404), ("/n/1/", 308), ("/n/x/", 404), ("/s/open", 200), ("/s/in%20progress", 200), ("/s/shut", 404),
        ("/p/a-b", 200), ("/p/a-B", 404), ("/p/a%0A", 404), ("/u/67e55044-10b1-426f-9247-bb680e5fe0c8", 200), ("/u/1", 404),
        ("/g/1", 200), ("/g/a", 404), ("/g/1/x/a", 200), ("/g/1/x/1", 404), ("/g/a/x/a", 404),
    ] {
        assert_eq!(get(&svc, uri).await.0, status, "{uri}");
    }
}

#[tokio::test]
async fn methods_are_looked_up_across_rules() {
    let svc = app(|route| {
        route.get("/users/{id}", || async { "show" }).where_number("id");
        route.post("/users/{name}", |Path(n): Path<String>| async move { n });
    });
    assert_eq!(send(&svc, "POST", "/users/5", &[]).await.1, "5");
    assert_eq!(send(&svc, "HEAD", "/users/5", &[]).await.0, 200);
    let (status, _, headers) = send(&svc, "DELETE", "/users/5", &[]).await;
    assert_eq!((status, headers[header::ALLOW].to_str().unwrap()), (405, "GET, POST, HEAD, OPTIONS"));
    let (status, _, headers) = send(&svc, "GET", "/users/ann", &[]).await;
    assert_eq!((status, headers[header::ALLOW].to_str().unwrap()), (405, "POST, OPTIONS"));
}

#[tokio::test]
async fn optional_parameters() {
    let svc = app(|route| {
        route.get("/posts/{page?}", |Path(page): Path<Option<u32>>, m: MatchedPath| async move { format!("{page:?} {}", m.0) }).name("posts");
        route.get("/archive/{year}/{month?}", |Path((y, m)): Path<(i32, Option<u32>)>| async move { format!("{y} {m:?}") }).where_number("month");
        route.get("/link", |urls: UrlFor| async move { Ok::<_, Error>(urls.url("posts", &[])? + " " + &urls.url("posts", &[("page", "2")])?) });
        route.get("/{lang?}", |Path(lang): Path<Option<String>>| async move { format!("home {lang:?}") }).where_in("lang", ["en", "ne"]);
    });
    assert_eq!(get(&svc, "/posts").await.1, "None /posts/{page?}");
    assert_eq!(get(&svc, "/posts/3").await.1, "Some(3) /posts/{page?}");
    assert_eq!(get(&svc, "/posts/x").await.0, 400);
    assert_eq!(get(&svc, "/archive/2027").await.1, "2027 None");
    assert_eq!(get(&svc, "/archive/2027/1").await.1, "2027 Some(1)");
    assert_eq!(get(&svc, "/archive/2027/x").await.0, 404);
    assert_eq!(get(&svc, "/link").await.1, "/posts /posts/2");
    assert_eq!(get(&svc, "/").await.1, "home None");
    assert_eq!(get(&svc, "/ne").await.1, "home Some(\"ne\")");
    assert_eq!(get(&svc, "/de").await.0, 404);
}

fn versions(route: &mut Route) {
    route.prefix("/api").version(1).deprecated("2027-01-01").sunset("2027-12-31").group(|route| {
        route.get("/posts", |v: ApiVersion| async move { format!("posts {v}") }).name("posts");
        route.get("/closed", || async { "x" }).middleware(|_: Request, _: Next| async { StatusCode::UNAUTHORIZED });
    });
    route.prefix("/api").version("v2").group(|route| {
        route.get("/posts", |v: ApiVersion| async move { if v == "2" { "new" } else { "?" } }).name("posts");
    });
}

#[tokio::test]
async fn versions_in_the_address() {
    let svc = app(versions);
    let (status, body, headers) = send(&svc, "GET", "/api/v1/posts", &[]).await;
    assert_eq!((status, body.as_str()), (200, "posts 1"));
    assert_eq!(headers["deprecation"], "@1798761600");
    assert_eq!(headers["sunset"], "Fri, 31 Dec 2027 00:00:00 GMT");
    let (status, _, headers) = send(&svc, "GET", "/api/v1/closed", &[]).await;
    assert!(status == 401 && headers.contains_key("sunset"), "refused requests are told too");
    let (_, body, headers) = send(&svc, "GET", "/api/v2/posts", &[]).await;
    assert!(body == "new" && !headers.contains_key("deprecation"));
    assert_eq!(get(&svc, "/api/posts").await.0, 404);

    let rows = App::bare().routes(versions).route_table();
    assert_eq!(rows[0].name.as_deref(), Some("v1.posts"));
    assert_eq!(rows[2].name.as_deref(), Some("v2.posts"));
    assert_eq!(rows[0].middleware, ["deprecated", "sunset"]);
    let spec = App::bare().routes(versions).openapi_spec(&OpenApi::new("T", "1"));
    assert_eq!(spec["paths"]["/api/v1/posts"]["get"]["deprecated"], true);
    assert!(spec["paths"]["/api/v2/posts"]["get"]["deprecated"].is_null());
}

fn by_header(route: &mut Route) {
    route.version("1").by_header("X-Api-Version").default_version().group(|route| {
        route.get("/posts/{id}", |Path(id): Path<u32>, v: ApiVersion| async move { format!("{v}:{id}") });
        route.delete("/posts/{id}", || async { "gone" });
    });
    route.version("2").by_header("X-Api-Version").group(|route| {
        route.get("/posts/{post}", |Path(id): Path<u32>, v: ApiVersion| async move { format!("{v}:{id}") });
        route.get("/new", || async { "new" }).middleware(cors());
    });
}

#[tokio::test]
async fn versions_in_a_header() {
    let svc = app(by_header);
    let ask = |uri: &'static str, method: &'static str, v: &'static str| {
        let svc = &svc;
        async move { send(svc, method, uri, if v.is_empty() { &[] } else { std::slice::from_ref(Box::leak(Box::new(("x-api-version", v)))) }).await }
    };
    let (_, body, headers) = ask("/posts/5", "GET", "").await;
    assert_eq!((body.as_str(), headers[header::VARY].to_str().unwrap()), ("1:5", "x-api-version"));
    assert_eq!(ask("/posts/5", "GET", "1").await.1, "1:5");
    assert_eq!(ask("/posts/5", "GET", "v2").await.1, "2:5");
    assert_eq!(ask("/posts/5", "DELETE", "2").await.0, 405);
    let (status, body, _) = ask("/posts/5", "GET", "9").await;
    assert!(status == 400 && body.contains("no version `9`") && body.contains("1, 2"), "{body}");
    let (status, body, _) = ask("/new", "GET", "").await;
    assert!(status == 400 && body.contains("x-api-version"), "{body}");
    let preflight = [("origin", "https://a.dev"), ("access-control-request-method", "GET")];
    let (status, _, headers) = send(&svc, "OPTIONS", "/new", &preflight).await;
    assert!(status == 204 && headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));

    let rows = App::bare().routes(by_header).route_table();
    assert_eq!(rows[0].version_header.as_deref(), Some("x-api-version: 1"));
    let spec = App::bare().routes(by_header).openapi_spec(&OpenApi::new("T", "1"));
    assert_eq!(spec["paths"]["/new"]["get"]["parameters"][0]["in"], "header");
}

#[test]
fn rules_and_optional_parameters_are_documented() {
    let spec = App::bare()
        .routes(|route| {
            route.get("/posts/{id}/{page?}", || async { "" }).where_in("id", ["a", "b"]).where_number("page");
        })
        .openapi_spec(&OpenApi::new("T", "1"));
    let long = &spec["paths"]["/posts/{id}/{page}"]["get"]["parameters"];
    assert_eq!(long[0]["schema"]["enum"], serde_json::json!(["a", "b"]));
    assert_eq!(long[1]["schema"]["type"], "integer");
    assert_eq!(spec["paths"]["/posts/{id}"]["get"]["parameters"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn the_first_middleware_of_a_route_runs_first() {
    async fn outer(_: Request, _: Next) -> &'static str {
        "outer"
    }
    async fn inner(_: Request, _: Next) -> &'static str {
        "inner"
    }
    let routes = |route: &mut Route| {
        route.get("/", || async { "" }).middleware(outer).middleware(inner);
    };
    assert_eq!(get(&app(routes), "/").await.1, "outer");
    assert_eq!(App::bare().routes(routes).route_table()[0].middleware, ["outer", "inner"]);
}

#[test]
fn mistakes_are_explained() {
    let h = || async { "" };
    for (message, words) in [
        (mistake(|r| { r.get("/a/{id}", h).where_number("idd"); }), "it has `{id}`"),
        (mistake(|r| { r.get("/a/{id}", h).where_("id", "("); }), "not a valid pattern"),
        (mistake(|r| r.prefix("/a").where_number("id").group(|r| { r.get("/", h); })), "needs a parameter `{id}`"),
        (mistake(|r| { r.get("/a/{id}", h); r.get("/a/{name}", h); }), "match the same addresses"),
        (mistake(|r| { r.get("/a", h); r.get("/a/{page?}", h); }), "match the same addresses"),
        (mistake(|r| { r.get("/{lang?}/a", h); }), "only other optional parameters"),
        (mistake(|r| r.version("1").sunset("soon").group(|_| {})), "2027-06-30"),
        (mistake(|r| r.version("1").default_version().group(|_| {})), "by_header"),
        (mistake(|r| r.prefix("/a").by_header("X-V").group(|_| {})), "need a version"),
        (mistake(|r| for v in [1, 2] { r.version(v).by_header("X-V").default_version().group(|r| { r.get("/a", h); }) }), "both the default"),
    ] {
        assert!(message.contains(words), "{message}");
    }
}
