use chyabrung_auth::*;
use chyabrung_core::prelude::*;
use chyabrung_core::{AppService, Body};
use http::header;

fn get(uri: &str, cookie: Option<&str>) -> Request {
    let mut b = http::Request::builder().uri(uri);
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    b.body(Body::empty()).unwrap()
}

fn cookie_of(res: &Response, name: &str) -> Option<String> {
    res.headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with(&format!("{name}=")))
        .map(|v| v.split(';').next().unwrap_or("").to_string())
}

fn jwt() -> Jwt {
    Jwt::new(b"0123456789abcdef0123456789abcdef".to_vec()).unwrap()
}

fn app() -> AppService {
    let key = Key::new(b"session-key-session-key-session-key!".to_vec()).unwrap();
    App::bare()
        .state(Roles::new().role("editor", &["posts.*"]))
        .middleware(sessions(key))
        .middleware(authenticate().jwt(jwt()))
        .routes(|route| {
            route.get("/count", |s: Session| async move {
                let n: u32 = s.get("n").unwrap_or(0) + 1;
                s.insert("n", &n).unwrap();
                n.to_string()
            });
            route.get("/login", |s: Session| async move {
                s.login(&Identity::new("7").with_role("editor")).unwrap();
                s.flash("msg", "welcome").unwrap();
                "ok"
            });
            route.get("/flash", |s: Session| async move { s.get_flash::<String>("msg").unwrap_or_default() });
            route.get("/me", |user: Auth| async move { user.id.clone() });
            route.get("/posts/edit", || async { "editing" }).middleware(require_permission("posts.edit"));
            route.prefix("/admin").middleware(require_role("admin").redirect_to("/login")).group(|route| {
                route.get("/", || async { "admin" });
            });
        })
        .into_service()
        .unwrap()
}

#[tokio::test]
async fn session_persists_and_login() {
    let svc = app();
    let res = svc.call(get("/count", None)).await;
    let c = cookie_of(&res, "chy_session").unwrap();
    assert_eq!(res.into_body().to_text().await.unwrap(), "1");
    let res = svc.call(get("/count", Some(&c))).await;
    assert_eq!(res.into_body().to_text().await.unwrap(), "2");

    // Tampered cookie is ignored
    let res = svc.call(get("/count", Some(&format!("{c}x")))).await;
    assert_eq!(res.into_body().to_text().await.unwrap(), "1");

    assert_eq!(svc.call(get("/me", None)).await.status(), StatusCode::UNAUTHORIZED);
    let res = svc.call(get("/login", None)).await;
    let c = cookie_of(&res, "chy_session").unwrap();
    let res = svc.call(get("/me", Some(&c))).await;
    let c2 = cookie_of(&res, "chy_session").unwrap_or(c.clone());
    assert_eq!(res.into_body().to_text().await.unwrap(), "7");
    // flash was consumed on /me; it's gone afterwards
    let res = svc.call(get("/flash", Some(&c2))).await;
    assert_eq!(res.into_body().to_text().await.unwrap(), "");

    // role permissions expanded from the Roles registry
    assert_eq!(svc.call(get("/posts/edit", Some(&c))).await.status(), StatusCode::OK);
    assert_eq!(svc.call(get("/admin", Some(&c))).await.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn flash_visible_on_next_request() {
    let svc = app();
    let res = svc.call(get("/login", None)).await;
    let c = cookie_of(&res, "chy_session").unwrap();
    let res = svc.call(get("/flash", Some(&c))).await;
    assert_eq!(res.into_body().to_text().await.unwrap(), "welcome");
}

#[tokio::test]
async fn jwt_bearer_and_guards() {
    let svc = app();
    let token = jwt().issue(&Identity::new("99").with_role("admin")).unwrap();
    let mut r = get("/admin", None);
    r.headers_mut().insert(header::AUTHORIZATION, format!("Bearer {token}").parse().unwrap());
    assert_eq!(svc.call(r).await.status(), StatusCode::OK);

    let mut r = get("/me", None);
    r.headers_mut().insert(header::AUTHORIZATION, "Bearer nope".parse().unwrap());
    assert_eq!(svc.call(r).await.status(), StatusCode::UNAUTHORIZED);

    // HTML visitors without auth are redirected to login
    let mut r = get("/admin", None);
    r.headers_mut().insert(header::ACCEPT, "text/html".parse().unwrap());
    let res = svc.call(r).await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn csrf_protection() {
    let svc = App::bare()
        .body_limit(4096)
        .middleware(csrf().exempt("/webhooks"))
        .routes(|route| {
            route.get("/form", |t: CsrfToken| async move { t.0 });
            route.post("/submit", |Form(f): Form<std::collections::HashMap<String, String>>| async move {
                f.get("title").cloned().unwrap_or_default()
            });
            route.post("/webhooks/x", || async { "hook" });
            route.post("/upload", |mut m: Multipart| async move {
                let mut n = 0;
                while let Ok(Some(_)) = m.next_field().await {
                    n += 1;
                }
                n.to_string()
            });
            route.put("/files/routed", || async { "routed" });
        })
        .mount("/files", std::sync::Arc::new(|_| Box::pin(async { StatusCode::ACCEPTED.into_response() })))
        .into_service()
        .unwrap();
    let res = svc.call(get("/form", None)).await;
    let cookie = cookie_of(&res, "chy_csrf").unwrap();
    let token = res.into_body().to_text().await.unwrap();
    let plain = cookie.trim_start_matches("chy_csrf=");
    assert!(!token.contains(plain), "compressed pages must not have the token itself");
    let again = |path: &'static str| svc.call(get(path, Some(&cookie)));
    assert_eq!(again("/form").await.into_body().to_text().await.unwrap(), token, "the page stays the same");
    assert_ne!(again("/form?q=guess").await.into_body().to_text().await.unwrap(), token);

    let post = |body: String, cookie: Option<&str>| {
        let mut b = http::Request::builder()
            .method("POST")
            .uri("/submit")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
        if let Some(c) = cookie {
            b = b.header(header::COOKIE, c);
        }
        b.body(Body::from(body)).unwrap()
    };
    assert_eq!(svc.call(post("title=x".into(), Some(&cookie))).await.status().as_u16(), 419);
    assert_eq!(svc.call(post(format!("title=x&_token={token}"), None)).await.status().as_u16(), 419);
    let large = format!("_token={token}&title={}", "x".repeat(5000));
    assert_eq!(svc.call(post(large, Some(&cookie))).await.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let res = svc.call(post(format!("title=hello&_token={token}"), Some(&cookie))).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.into_body().to_text().await.unwrap(), "hello");
    assert_eq!(svc.call(post(format!("title=x&_token={plain}"), Some(&cookie))).await.status(), StatusCode::OK);

    let r = http::Request::builder().method("POST").uri("/webhooks/x").body(Body::empty()).unwrap();
    assert_eq!(svc.call(r).await.status(), StatusCode::OK);

    // Multipart forms (file uploads) can carry `_token` as a field.
    let multipart = |tok: &str| {
        let body = format!(
            "--XX\r\nContent-Disposition: form-data; name=\"_token\"\r\n\r\n{tok}\r\n--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.txt\"\r\n\r\nhi\r\n--XX--\r\n"
        );
        http::Request::builder()
            .method("POST")
            .uri("/upload")
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=XX")
            .header(header::COOKIE, &cookie)
            .body(Body::from(body))
            .unwrap()
    };
    let res = svc.call(multipart(&token)).await;
    assert_eq!(res.status(), StatusCode::OK);
    // The handler still sees the whole form after the token was read.
    assert_eq!(res.into_body().to_text().await.unwrap(), "2");
    assert_eq!(svc.call(multipart("wrong")).await.status().as_u16(), 419);

    // File mounts check signed URLs instead of the session.
    let put = http::Request::builder().method("PUT").uri("/files/a.txt").body(Body::empty()).unwrap();
    assert_eq!(svc.call(put).await.status(), StatusCode::ACCEPTED);
    let put = http::Request::builder().method("PUT").uri("/files/routed").body(Body::empty()).unwrap();
    assert_eq!(svc.call(put).await.status().as_u16(), 419);

    // A planted, malformed cookie is ignored and replaced with a fresh token.
    let mut r = get("/form", None);
    r.headers_mut().insert(header::COOKIE, "chy_csrf=%22%3E%3Cscript%3Ealert(1)%3C%2Fscript%3Exxxxxxxxxxxxxxxxxxxxxxxx".parse().unwrap());
    let res = svc.call(r).await;
    assert!(cookie_of(&res, "chy_csrf").is_some());
    assert!(!res.into_body().to_text().await.unwrap().contains('<'));
}

#[test]
fn passwords() {
    let h = password::hash("s3cret").unwrap();
    assert!(h.starts_with("$argon2id$"));
    assert!(password::verify("s3cret", &h));
    assert!(!password::verify("nope", &h));
    assert!(!password::verify("s3cret", "garbage"));
}

#[test]
fn password_check_handles_missing_users() {
    let h = password::hash("s3cret").unwrap();
    assert!(password::check("s3cret", Some(&h)));
    assert!(!password::check("nope", Some(&h)));
    assert!(!password::check("s3cret", None));
}

fn post_form(uri: &str, body: String, cookie: &str) -> Request {
    http::Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(header::COOKIE, cookie)
        .body(Body::from(body))
        .unwrap()
}

fn session_csrf_app() -> AppService {
    let key = Key::new(b"session-key-session-key-session-key!".to_vec()).unwrap();
    App::bare()
        .middleware(sessions(key))
        .middleware(csrf())
        .routes(|route| {
            route.get("/form", |t: CsrfToken| async move { t.0 });
            route.post("/login", |s: Session| async move {
                s.login(&Identity::new("1")).unwrap();
                "in"
            });
            route.post("/submit", || async { "ok" });
            route.post("/whoami", |id: Option<Auth>| async move { id.map(|a| a.0.id).unwrap_or_else(|| "nobody".into()) });
        })
        .into_service()
        .unwrap()
}

#[tokio::test]
async fn csrf_with_sessions_ignores_planted_cookies() {
    let svc = session_csrf_app();
    let res = svc.call(get("/form", None)).await;
    let session = cookie_of(&res, "chy_session").unwrap();
    let token = res.into_body().to_text().await.unwrap();

    // The real token works.
    let res = svc.call(post_form("/submit", format!("_token={token}"), &session)).await;
    assert_eq!(res.status(), StatusCode::OK);

    // A well-formed token planted in `chy_csrf` (e.g. by a sibling subdomain)
    // and echoed in the form does not match the session.
    let planted = "a".repeat(43);
    let cookies = format!("{session}; chy_csrf={planted}");
    let res = svc.call(post_form("/submit", format!("_token={planted}"), &cookies)).await;
    assert_eq!(res.status().as_u16(), 419);
}

#[tokio::test]
async fn csrf_token_changes_on_login() {
    let svc = session_csrf_app();
    let res = svc.call(get("/form", None)).await;
    let session = cookie_of(&res, "chy_session").unwrap();
    let before = res.into_body().to_text().await.unwrap();

    let res = svc.call(post_form("/login", format!("_token={before}"), &session)).await;
    assert_eq!(res.status(), StatusCode::OK);
    let session = cookie_of(&res, "chy_session").unwrap();
    let after = cookie_of(&res, "chy_csrf").unwrap().trim_start_matches("chy_csrf=").to_string();
    assert_ne!(before, after);

    assert_eq!(svc.call(post_form("/submit", format!("_token={before}"), &session)).await.status().as_u16(), 419);
    assert_eq!(svc.call(post_form("/submit", format!("_token={after}"), &session)).await.status(), StatusCode::OK);
}

#[tokio::test]
async fn bearer_header_does_not_carry_a_session_login_past_csrf() {
    let svc = session_csrf_app();
    let res = svc.call(get("/form", None)).await;
    let session = cookie_of(&res, "chy_session").unwrap();
    let token = res.into_body().to_text().await.unwrap();
    let res = svc.call(post_form("/login", format!("_token={token}"), &session)).await;
    let session = cookie_of(&res, "chy_session").unwrap();

    // A bogus Bearer header skips the CSRF check, but then the session login is not used.
    let mut r = post_form("/whoami", String::new(), &session);
    r.headers_mut().insert(header::AUTHORIZATION, "Bearer junk".parse().unwrap());
    assert_eq!(svc.call(r).await.into_body().to_text().await.unwrap(), "nobody");
}

#[tokio::test]
async fn expired_jwt_cookie_does_not_lock_visitors_out() {
    let svc = App::bare()
        .middleware(authenticate().jwt(jwt()).jwt_cookie("token"))
        .routes(|route| {
            route.get("/", || async { "home" });
            route.get("/me", |user: Auth| async move { user.id.clone() });
        })
        .into_service()
        .unwrap();
    let expired = jwt().issue(&serde_json::json!({"id": "1", "exp": 1000})).unwrap();
    let res = svc.call(get("/", Some(&format!("token={expired}")))).await;
    assert_eq!(res.status(), StatusCode::OK);
    let res = svc.call(get("/me", Some(&format!("token={expired}")))).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let good = jwt().issue(&Identity::new("9")).unwrap();
    let res = svc.call(get("/me", Some(&format!("token={good}")))).await;
    assert_eq!(res.into_body().to_text().await.unwrap(), "9");

    // A bad Bearer header is still reported.
    let mut r = get("/", None);
    r.headers_mut().insert(header::AUTHORIZATION, format!("Bearer {expired}").parse().unwrap());
    assert_eq!(svc.call(r).await.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn session_logins_get_role_permissions_without_authenticate() {
    let key = Key::new(b"session-key-session-key-session-key!".to_vec()).unwrap();
    let svc = App::bare()
        .state(Roles::new().role("editor", &["posts.*"]))
        .middleware(sessions(key))
        .routes(|route| {
            route.get("/login", |s: Session| async move {
                s.login(&Identity::new("7").with_role("editor")).unwrap();
                "ok"
            });
            route.get("/posts/edit", || async { "editing" }).middleware(require_permission("posts.edit"));
        })
        .into_service()
        .unwrap();
    let res = svc.call(get("/login", None)).await;
    let c = cookie_of(&res, "chy_session").unwrap();
    let res = svc.call(get("/posts/edit", Some(&c))).await;
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn invalid_browser_forms_go_back_to_the_form() {
    use chyabrung_core::{FormState, ValidationErrors};
    async fn save(Form(_): Form<Vec<(String, String)>>) -> Result<&'static str> {
        let mut errors = ValidationErrors::new();
        errors.add("title", "Taken");
        Err(errors.into())
    }
    let svc = App::bare()
        .middleware(sessions(Key::generate()))
        .routes(|route| {
            route.post("/save", save);
            route.get("/state", |f: Option<Extension<FormState>>| async move {
                f.map(|f| format!("{} {}", f.0.errors["title"][0], f.0.old["title"])).unwrap_or_default()
            });
        })
        .into_service()
        .unwrap();
    let post = |accept: &str, referer: &str| {
        let mut r = post_form("/save", "title=Hi&password=x".into(), "");
        for (k, v) in [("accept", accept), ("host", "a.test"), ("referer", referer)] {
            r.headers_mut().insert(http::HeaderName::from_bytes(k.as_bytes()).unwrap(), v.parse().unwrap());
        }
        svc.call(r)
    };
    let res = post("text/html", "http://a.test/posts/new?x=1").await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    assert_eq!(res.headers()[header::LOCATION], "/posts/new?x=1");
    let session = cookie_of(&res, "chy_session").unwrap();
    let res = svc.call(get("/state", Some(&session))).await;
    assert_eq!(res.into_body().to_text().await.unwrap(), "Taken Hi");

    // API clients get the 422, and nobody is sent to another site.
    assert_eq!(post("application/json", "http://a.test/x").await.status().as_u16(), 422);
    assert_eq!(post("text/html", "http://evil.test/x").await.status().as_u16(), 422);
    assert_eq!(post("text/html", "http://a.test//evil.test").await.headers()[header::LOCATION], "/evil.test");
}
