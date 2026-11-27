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
        .get("/count", |s: Session| async move {
            let n: u32 = s.get("n").unwrap_or(0) + 1;
            s.insert("n", &n).unwrap();
            n.to_string()
        })
        .get("/login", |s: Session| async move {
            s.login(&Identity::new("7").with_role("editor")).unwrap();
            s.flash("msg", "welcome").unwrap();
            "ok"
        })
        .get("/flash", |s: Session| async move { s.get_flash::<String>("msg").unwrap_or_default() })
        .get("/me", |Auth(u): Auth| async move { u.id })
        .group("/posts", |r| r.middleware(require_permission("posts.edit")).get("/edit", || async { "editing" }))
        .group("/admin", |r| r.middleware(require_role("admin").redirect_to("/login")).get("/", || async { "admin" }))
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
        .middleware(csrf().exempt("/webhooks"))
        .get("/form", |t: CsrfToken| async move { t.0 })
        .post("/submit", |Form(f): Form<std::collections::HashMap<String, String>>| async move {
            f.get("title").cloned().unwrap_or_default()
        })
        .post("/webhooks/x", || async { "hook" })
        .post("/upload", |mut m: Multipart| async move {
            let mut n = 0;
            while let Ok(Some(_)) = m.next_field().await {
                n += 1;
            }
            n.to_string()
        })
        .into_service()
        .unwrap();
    let res = svc.call(get("/form", None)).await;
    let cookie = cookie_of(&res, "chy_csrf").unwrap();
    let token = res.into_body().to_text().await.unwrap();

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
    let res = svc.call(post(format!("title=hello&_token={token}"), Some(&cookie))).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.into_body().to_text().await.unwrap(), "hello");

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
    assert_eq!(svc.call(multipart(&token)).await.status(), StatusCode::OK);
    assert_eq!(svc.call(multipart("wrong")).await.status().as_u16(), 419);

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
