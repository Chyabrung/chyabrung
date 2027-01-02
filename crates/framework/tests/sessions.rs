//! Sessions in the database: remembered, ended everywhere, and never revived.

use chyabrung::prelude::*;
use chyabrung_testing::{travel, TestClient};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[path = "../../cli/starter/migrations/20260101000001_create_sessions_table.rs"]
mod migration;

const KEY: &[u8] = b"session-key-session-key-session-key!";

fn key() -> Key {
    Key::new(KEY.to_vec()).unwrap()
}

fn routes(route: &mut Route) {
    route.get("/login/{id}", |s: Session, Path(id): Path<String>, Query(q): Query<JsonValue>| async move {
        if let Some(on) = q["remember"].as_str() {
            s.remember(on == "yes")?;
        }
        s.login(&Identity::new(id))?;
        Ok::<_, Error>("in")
    });
    route.get("/me", |user: Auth| async move { user.id.clone() });
    route.get("/logout", |s: Session| async move {
        s.logout();
        "out"
    });
    route.get("/others", |s: Session| async move { s.logout_others().await.map(|_| "done") });
    route.get("/reset/{id}", |s: Session, Path(id): Path<String>| async move { s.logout_user(id).await.map(|_| "done") });
    route.get("/cart/{size}", |s: Session, Path(size): Path<usize>| async move { s.insert("cart", &"x".repeat(size)).map(|_| "put") });
    route.get("/size", |s: Session| async move { s.get::<String>("cart").unwrap_or_default().len().to_string() });
}

async fn body(c: &TestClient, url: &str, cookie: &str) -> (u16, String, Option<String>) {
    let res = Box::pin(c.get(url).header("cookie", cookie).send()).await;
    let set = res.headers.get_all("set-cookie").iter().filter_map(|v| v.to_str().ok()).find(|v| v.starts_with("chy_session=")).map(str::to_owned);
    (res.status.as_u16(), res.text(), set)
}

fn cookie(set: &Option<String>) -> String {
    set.as_deref().expect("a session cookie").split(';').next().unwrap().to_string()
}

/// The same server, without cookies of its own.
fn client(db: &Db) -> TestClient {
    TestClient::new(App::bare().state(db.clone()).middleware(database_sessions(key())).routes(routes))
}

async fn scenario(db: Db) {
    let mut schema = Schema::new(db.dialect());
    migration::down(&mut schema);
    migration::up(&mut schema);
    for sql in schema.statements() {
        db.execute_script(sql).await.unwrap();
    }
    let rows = || async { db.table("sessions").where_("ended", false).count().await.unwrap() };
    let c = || client(&db);

    Box::pin(async {
        let (_, _, visitor) = body(&c(), "/cart/20", "").await;
        assert_eq!(rows().await, 0, "a visitor has no row");
        assert_eq!(body(&c(), "/size", &cookie(&visitor)).await.1, "20");
        let (_, _, big) = body(&c(), "/cart/9000", &cookie(&visitor)).await;
        assert_eq!(rows().await, 1, "too large for a cookie");
        assert!(cookie(&big).len() < 200);
        assert_eq!(body(&c(), "/size", &cookie(&big)).await.1, "9000");

        let (_, _, laptop) = body(&c(), "/login/7", &cookie(&visitor)).await;
        let (_, _, phone) = body(&c(), "/login/7", "").await;
        let (_, _, ann) = body(&c(), "/login/8", "").await;
        for (who, id) in [(&laptop, "7"), (&phone, "7"), (&ann, "8")] {
            assert_eq!(body(&c(), "/me", &cookie(who)).await.1, id);
        }
        assert_eq!(body(&c(), "/size", &cookie(&laptop)).await.1, "20", "the cart is kept");
        let stored = serde_json::to_string(&db.table("sessions").get_json().await.unwrap()).unwrap();
        let id = cookie(&phone).split('=').nth(1).unwrap().split('.').next().unwrap().to_string();
        assert!(!stored.contains(&id), "only a hash is stored");
    })
    .await;

    Box::pin(async {
        let (_, _, laptop) = body(&c(), "/login/7", "").await;
        let (_, _, phone) = body(&c(), "/login/7", "").await;
        let (_, _, ann) = body(&c(), "/login/8", "").await;
        let (status, _, fresh) = body(&c(), "/others", &cookie(&laptop)).await;
        assert_eq!(status, 200);
        assert_eq!(body(&c(), "/me", &cookie(&fresh)).await.1, "7", "this device stays logged in");
        assert_eq!(body(&c(), "/me", &cookie(&laptop)).await.0, 401, "a copy of the old cookie does not");
        assert_eq!(body(&c(), "/me", &cookie(&phone)).await.0, 401);
        assert_eq!(body(&c(), "/me", &cookie(&ann)).await.1, "8", "somebody else");

        let (_, _, out) = body(&c(), "/logout", &cookie(&fresh)).await;
        assert_eq!(body(&c(), "/me", &cookie(&fresh)).await.0, 401, "a stolen cookie stops at logout");
        assert_eq!(body(&c(), "/me", &cookie(&out)).await.0, 401);

        body(&c(), "/reset/8", "").await;
        assert_eq!(body(&c(), "/me", &cookie(&ann)).await.0, 401);
        assert_eq!(body(&c(), "/others", "").await.0, 401, "nobody is logged in");
    })
    .await;

    Box::pin(async {
        let (_, _, plain) = body(&c(), "/login/7", "").await;
        let (_, _, yes) = body(&c(), "/login/7?remember=yes", "").await;
        let (_, _, no) = body(&c(), "/login/7?remember=no", "").await;
        assert!(plain.as_deref().unwrap().contains("Max-Age=604800"), "{plain:?}");
        assert!(yes.as_deref().unwrap().contains("Max-Age=2592000"), "{yes:?}");
        assert!(!no.as_deref().unwrap().contains("Max-Age"), "{no:?}");
        travel(8.days());
        assert_eq!(body(&c(), "/me", &cookie(&plain)).await.0, 401);
        assert_eq!(body(&c(), "/me", &cookie(&no)).await.0, 401);
        assert_eq!(body(&c(), "/me", &cookie(&yes)).await.1, "7");
        body(&c(), "/login/9", "").await;
        assert_eq!(rows().await, 2, "expired sessions are deleted");
        travel(30.days());
        assert_eq!(body(&c(), "/me", &cookie(&yes)).await.0, 401);
    })
    .await;
}

#[chyabrung::test]
async fn sqlite() {
    scenario(Db::memory().await.unwrap()).await;
}

#[chyabrung::test]
async fn postgres() {
    let Ok(url) = std::env::var("CHY_TEST_POSTGRES_URL") else { return };
    scenario(Db::connect(&url).await.unwrap()).await;
}

#[chyabrung::test]
async fn mysql() {
    let Ok(url) = std::env::var("CHY_TEST_MYSQL_URL") else { return };
    scenario(Db::connect(&url).await.unwrap()).await;
}

async fn table(db: &Db) {
    let mut schema = Schema::new(db.dialect());
    migration::up(&mut schema);
    for sql in schema.statements() {
        db.execute_script(sql).await.unwrap();
    }
}

#[chyabrung::test]
async fn a_slow_request_cannot_undo_a_logout() {
    let db = Db::memory().await.unwrap();
    table(&db).await;
    let (slow, go) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    let ran = Arc::new(AtomicBool::new(false));
    let (slow2, go2, ran2) = (slow.clone(), go.clone(), ran.clone());
    let app = App::bare().state(db.clone()).middleware(database_sessions(key())).routes(routes).routes(move |route| {
        route.get("/slow", move |s: Session| {
            let (slow, go, ran) = (slow2.clone(), go2.clone(), ran2.clone());
            async move {
                slow.notify_one();
                go.notified().await;
                ran.store(true, Ordering::SeqCst);
                s.insert("seen", &true).map(|_| "slow")
            }
        });
    });
    let c = Arc::new(TestClient::new(app));
    let (_, _, me) = body(&c, "/login/7", "").await;
    let (cookie, c2) = (cookie(&me), c.clone());
    let late = { let cookie = cookie.clone(); tokio::spawn(async move { body(&c2, "/slow", &cookie).await }) };
    slow.notified().await;
    body(&c, "/reset/7", "").await;
    go.notify_one();
    let (_, _, set) = late.await.unwrap();
    assert!(ran.load(Ordering::SeqCst) && set.is_none());
    assert_eq!(body(&c, "/me", &cookie).await.0, 401);
}

#[chyabrung::test]
async fn a_login_of_the_cookie_store_is_not_taken_over() {
    let db = Db::memory().await.unwrap();
    table(&db).await;
    let old = TestClient::new(App::bare().middleware(sessions(key())).routes(routes));
    let (_, _, me) = body(&old, "/login/7", "").await;
    assert_eq!(body(&old, "/me", &cookie(&me)).await.1, "7");
    assert_eq!(body(&client(&db), "/me", &cookie(&me)).await.0, 401);
    let res = old.get("/others").header("cookie", &cookie(&me)).send().await;
    assert_eq!(res.status.as_u16(), 500, "cookies cannot be ended from the server");
}

#[chyabrung::test]
async fn a_database_that_is_away_logs_nobody_out() {
    let db = Db::memory().await.unwrap();
    table(&db).await;
    let c = TestClient::new(App::bare().state(db.clone()).middleware(database_sessions(key())).middleware(csrf()).routes(routes));
    let (_, _, me) = body(&c, "/login/7", "").await;
    db.execute_script("ALTER TABLE sessions RENAME TO away").await.unwrap();
    let (status, _, set) = body(&c, "/size", &cookie(&me)).await;
    assert!(set.is_none(), "the cookie of the login was replaced: {set:?}");
    assert_eq!(status, 500);
    db.execute_script("ALTER TABLE away RENAME TO sessions").await.unwrap();
    assert_eq!(body(&c, "/me", &cookie(&me)).await.1, "7");
}
