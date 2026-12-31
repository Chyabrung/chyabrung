//! API tokens: made, listed, limited, expired and revoked.

use chyabrung::prelude::*;
use chyabrung_testing::{travel, TestClient};

#[path = "../../cli/assets/migrations/api_tokens.rs"]
mod migration;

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

async fn scenario(db: Db) {
    tables(&db).await;
    let jwt = Jwt::new(b"0123456789abcdef0123456789abcdef".to_vec()).unwrap();
    let roles = Roles::new().role("admin", &["*"]).role("user", &["posts.read"]);
    let app = App::bare().state(db.clone()).state(roles).middleware(authenticate().jwt(jwt.clone()).api_tokens(Member::identity)).routes(|route| {
        route.get("/me", |user: Auth<Member>| async move { user.role.clone() });
        route.get("/admin", || async { "admin" }).middleware(require_role("admin"));
        route.get("/read", || async { "read" }).middleware(require_permission("posts.read"));
        route.get("/write", || async { "write" }).middleware(require_permission("posts.write"));
        route.get("/account", || async { "account" }).middleware(require_login());
    });
    let c = TestClient::new(app);
    let get = |url: &str, token: &str| Box::pin(c.get(url).bearer(token).send());

    // Boxed: this many requests in one test need more stack than a test thread has.
    Box::pin(db.scope(async {
        let all = ApiToken::create(1, " My laptop ").await.unwrap();
        assert!(all.token.starts_with("chy_") && all.token.len() > 40);
        get("/me", &all.token).await.assert_see("admin");
        for url in ["/admin", "/read", "/write"] {
            get(url, &all.token).await.assert_ok();
        }
        get("/account", &all.token).await.assert_forbidden();
        get("/account", &jwt.issue(&Identity::new("1")).unwrap()).await.assert_ok();
        c.get("/account").send().await.assert_unauthorized();

        let limited = ApiToken::create(1, "Reader").permissions(["posts.read"]).expires_in(2.days()).await.unwrap();
        get("/read", &limited.token).await.assert_ok();
        get("/write", &limited.token).await.assert_forbidden();
        get("/admin", &limited.token).await.assert_forbidden();
        let greedy = ApiToken::create(2, "Greedy").permissions(["*"]).await.unwrap();
        get("/read", &greedy.token).await.assert_ok();
        get("/write", &greedy.token).await.assert_forbidden();

        let list = ApiToken::list(1).await.unwrap();
        assert_eq!(list.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Reader", "My laptop"]);
        assert!(list[0].last_used_at.is_some() && list[0].expires_at.is_some() && list[1].expires_at.is_none());
        let stored = serde_json::to_string(&db.table("api_tokens").get_json().await.unwrap()).unwrap();
        assert!(!stored.contains(&all.token[4..]), "only a hash is stored");

        travel(3.days());
        get("/read", &limited.token).await.assert_unauthorized().assert_json_path("error.code", "token_expired");
        get("/me", &all.token).await.assert_ok();

        assert_eq!(ApiToken::revoke(2, all.info.id).await.unwrap_err().status().as_u16(), 404, "not their token");
        ApiToken::revoke(1, all.info.id).await.unwrap();
        get("/me", &all.token).await.assert_unauthorized();
        get("/me", "chy_nope").await.assert_unauthorized();
        get("/me", "nope").await.assert_unauthorized();

        db.table("members").where_("id", 2).update(&json!({ "role": "guest" })).await.unwrap();
        get("/read", &greedy.token).await.assert_forbidden();
        db.table("members").where_("id", 2).delete().await.unwrap();
        get("/me", &greedy.token).await.assert_unauthorized();
        assert_eq!(ApiToken::revoke_all(2).await.unwrap(), 1);
        assert_eq!(ApiToken::create(1, " ").await.unwrap_err().status().as_u16(), 422);
    }))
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
