//! Where a user is logged in, and logins with an access and a refresh token.

use chyabrung::auth::{Device, MemoryStore, SessionMiddleware};
use chyabrung::prelude::*;
use chyabrung_testing::{travel, TestClient, TestResponse};

#[path = "../../cli/starter/migrations/20260101000001_create_sessions_table.rs"]
mod migration;

const CHROME: &str = "Mozilla/5.0 (Windows NT 10.0) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";

#[model]
struct Member {
    id: i64,
    role: String,
}

impl Member {
    fn identity(&self) -> Identity {
        Identity::new(self.id.to_string()).with_role(self.role.clone())
    }
}

fn key() -> Key {
    Key::new(b"session-key-session-key-session-key!".to_vec()).unwrap()
}

fn jwt() -> Jwt {
    Jwt::with_key(key().derive("jwt")).ttl(15.minutes())
}

fn routes(route: &mut Route) {
    route.get("/login/{id}", |s: Session, Path(id): Path<String>| async move { s.login(&Identity::new(id)).map(|_| "in") });
    route.get("/me", |user: Auth| async move { format!("{} {}", user.id, user.roles.join(",")) });
    route.get("/devices", |s: Session| async move { s.devices().await.map(Json) });
    route.get("/end/{id}", |s: Session, Path(id): Path<String>| async move { s.logout_device(&id).await.map(|_| "ended") });
    route.get("/others", |s: Session| async move { s.logout_others().await.map(|_| "done") });
    route.get("/reset/{id}", |s: Session, Path(id): Path<String>| async move { s.logout_user(id).await.map(|_| "done") });
    route.get("/token/{id}", |t: Tokens, Path(id): Path<i64>| async move { Ok::<_, Error>(Json(t.login(&Member::find(id).await?.identity()).await?)) });
    route.get("/refresh/{token}", |t: Tokens, Path(token): Path<String>| async move { t.refresh(&token, Member::identity).await.map(Json) });
    route.get("/revoke/{token}", |t: Tokens, Path(token): Path<String>| async move { t.logout(&token).await.map(|_| "out") });
}

fn browser(app: App) -> TestClient {
    TestClient::new(app.routes(routes))
}

fn app(db: &Db) -> App {
    App::bare().state(db.clone()).state(jwt()).middleware(database_sessions(key())).middleware(authenticate().jwt(jwt()))
}

async fn get(c: &TestClient, url: &str) -> TestResponse {
    Box::pin(c.get(url).header("user-agent", CHROME).send()).await
}

async fn get_as(c: &TestClient, url: &str, access: &str) -> TestResponse {
    Box::pin(c.get(url).header("user-agent", "MyShop/2.1 (iPhone; iOS 18.0)").bearer(access).send()).await
}

async fn devices(res: TestResponse) -> Vec<(String, String, bool)> {
    assert_eq!(res.status.as_u16(), 200, "{}", res.text());
    let list: Vec<JsonValue> = res.json();
    list.iter().map(|d| (d["id"].as_str().unwrap().into(), d["name"].as_str().unwrap().into(), d["current"].as_bool().unwrap())).collect()
}

async fn pair(c: &TestClient, url: &str) -> (String, String) {
    let res = get(c, url).await;
    assert_eq!(res.status.as_u16(), 200, "{url}: {}", res.text());
    let pair: JsonValue = res.json();
    assert_eq!((pair["token_type"].as_str(), pair["expires_in"].as_i64()), (Some("Bearer"), Some(900)));
    (pair["access_token"].as_str().unwrap().into(), pair["refresh_token"].as_str().unwrap().into())
}

async fn refused(c: &TestClient, token: &str) {
    get(c, &format!("/refresh/{token}")).await.assert_unauthorized().assert_json_path("error.code", "login_ended");
}

async fn tables(db: &Db) {
    let mut schema = Schema::new(db.dialect());
    schema.drop_if_exists("members");
    migration::down(&mut schema);
    schema.create("members", |table| {
        table.id();
        table.string("role");
    });
    migration::up(&mut schema);
    for sql in schema.statements() {
        db.execute_script(sql).await.unwrap();
    }
    for role in ["admin", "user"] {
        db.table("members").insert(&json!({ "role": role })).await.unwrap();
    }
}

async fn listing(laptop: TestClient, phone: TestClient, ann: TestClient) {
    get(&laptop, "/devices").await.assert_unauthorized();
    get(&laptop, "/login/1").await.assert_ok();
    travel(5.minutes());
    get(&phone, "/login/1").await.assert_ok();
    get(&ann, "/login/2").await.assert_ok();

    let seen = devices(get(&laptop, "/devices").await).await;
    assert_eq!(seen.iter().map(|d| (d.1.as_str(), d.2)).collect::<Vec<_>>(), [("Chrome on Windows", true), ("Chrome on Windows", false)]);
    let raw: Vec<JsonValue> = get(&laptop, "/devices").await.json();
    assert_ne!(raw[0]["logged_in_at"], raw[0]["last_active_at"], "used after the login");

    get(&ann, &format!("/end/{}", seen[1].0)).await.assert_not_found();
    get(&phone, "/me").await.assert_ok();
    get(&laptop, &format!("/end/{}", seen[1].0)).await.assert_ok();
    get(&phone, "/me").await.assert_unauthorized();
    get(&laptop, &format!("/end/{}", seen[1].0)).await.assert_not_found();
    get(&laptop, &format!("/end/{}", seen[0].0)).await.assert_ok();
    get(&laptop, "/me").await.assert_unauthorized();
    get(&ann, "/me").await.assert_ok();
}

async fn rotation(db: &Db) {
    let c = browser(app(db));
    let (access, first) = pair(&c, "/token/1").await;
    get_as(&c, "/me", &access).await.assert_see("1 admin");
    let stored = serde_json::to_string(&db.table("sessions").get_json().await.unwrap()).unwrap();
    let (login, secret) = first.strip_prefix("chyr_").unwrap().split_once('.').unwrap();
    assert!(!stored.contains(login) && !stored.contains(secret), "only hashes are stored");

    db.table("members").where_("id", 1).update(&json!({ "role": "guest" })).await.unwrap();
    let (access, second) = pair(&c, &format!("/refresh/{first}")).await;
    assert_ne!(first, second);
    get_as(&c, "/me", &access).await.assert_see("1 guest");
    assert_eq!(pair(&c, &format!("/refresh/{first}")).await.1, second, "the answer was lost: the same one again");
    let (_, third) = pair(&c, &format!("/refresh/{second}")).await;

    travel(31.seconds());
    refused(&c, &second).await;
    refused(&c, &third).await;

    let (_, old) = pair(&c, "/token/1").await;
    let (_, new) = pair(&c, &format!("/refresh/{old}")).await;
    pair(&c, &format!("/refresh/{new}")).await;
    refused(&c, &old).await;

    let (_, token) = pair(&c, "/token/1").await;
    get(&c, &format!("/revoke/{token}")).await.assert_ok();
    get(&c, &format!("/revoke/{token}")).await.assert_ok();
    get(&c, "/revoke/nonsense").await.assert_ok();
    refused(&c, &token).await;
    for bad in ["nonsense", "chyr_", "chyr_a.b", &token.replace("chyr_", "chy_")] {
        refused(&c, bad).await;
    }

    let (access, token) = pair(&c, "/token/1").await;
    travel(16.minutes());
    get_as(&c, "/me", &access).await.assert_unauthorized().assert_json_path("error.code", "token_expired");
    travel(29.days());
    let (_, token) = pair(&c, &format!("/refresh/{token}")).await;
    travel(29.days());
    let (_, token) = pair(&c, &format!("/refresh/{token}")).await;
    travel(31.days());
    refused(&c, &token).await;

    let (_, token) = pair(&c, "/token/2").await;
    db.table("members").where_("id", 2).delete().await.unwrap();
    refused(&c, &token).await;
}

async fn together(db: &Db) {
    let (laptop, app_) = (browser(app(db)), browser(app(db)));
    get(&laptop, "/login/1").await.assert_ok();
    let (access, token) = pair(&app_, "/token/1").await;
    let seen = devices(get_as(&app_, "/devices", &access).await).await;
    assert_eq!(seen.iter().map(|d| d.2).collect::<Vec<_>>(), [true, false], "{seen:?}");

    get_as(&app_, "/others", &access).await.assert_ok();
    get(&laptop, "/me").await.assert_unauthorized();
    let (access, token) = pair(&app_, &format!("/refresh/{token}")).await;
    let seen = devices(get_as(&app_, "/devices", &access).await).await;
    assert!(seen.len() == 1 && seen[0].2, "{seen:?}");

    get(&laptop, "/login/1").await.assert_ok();
    get(&laptop, "/others").await.assert_ok();
    refused(&app_, &token).await;
    get(&laptop, "/me").await.assert_ok();

    let (_, token) = pair(&app_, "/token/1").await;
    get(&laptop, "/reset/1").await.assert_ok();
    refused(&app_, &token).await;
}

async fn scenario(db: Db) {
    tables(&db).await;
    Box::pin(listing(browser(app(&db)), browser(app(&db)), browser(app(&db)))).await;
    Box::pin(together(&db)).await;
    Box::pin(rotation(&db)).await;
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

#[chyabrung::test]
async fn sessions_in_memory() {
    let store = MemoryStore::new(key());
    let app = || browser(App::bare().middleware(SessionMiddleware::new(store.clone())));
    listing(app(), app(), app()).await;
}

#[chyabrung::test]
async fn two_refreshes_at_once_get_the_same_answer() {
    let db = Db::memory().await.unwrap();
    tables(&db).await;
    let c = browser(app(&db));
    let (_, token) = pair(&c, "/token/1").await;
    let url = format!("/refresh/{token}");
    let (a, b) = tokio::join!(pair(&c, &url), pair(&c, &url));
    assert_eq!(a.1, b.1);
    pair(&c, &format!("/refresh/{}", a.1)).await;
}

#[chyabrung::test]
async fn tokens_need_the_database() {
    let c = browser(App::bare().state(jwt()).middleware(sessions(key())));
    get(&c, "/refresh/chyr_a.b").await.assert_status(500);
    get(&c, "/login/1").await.assert_ok();
    get(&c, "/devices").await.assert_status(500);
    let _: Option<Device> = None;
}
