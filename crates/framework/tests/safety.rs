//! Queries that must never reach too far, and things several servers do at
//! once. On SQLite, and on real servers when `CHY_TEST_POSTGRES_URL` /
//! `CHY_TEST_MYSQL_URL` are set (the `safe_*` tables are dropped and recreated).

use chyabrung::db::cache::DatabaseStore;
use chyabrung::db::{Dialect, Migrator, Schema};
use chyabrung::prelude::*;
use chyabrung::tenancy::{Tenant, TenantDb};

#[model(table = "safe_notes")]
struct Note {
    id: i64,
    tenant_id: String,
    title: String,
    deleted_at: Option<String>,
}

#[model(table = "safe_users")]
struct Member {
    id: i64,
    #[belongs_to_many(pivot = "safe_links", foreign_pivot_key = "member_id", related_pivot_key = "team_id")]
    teams: Vec<Team>,
}

#[model(table = "safe_teams")]
struct Team {
    id: i64,
}

/// Many requests link the same two rows: one link, and no errors.
async fn links_are_made_once(db: &Db) {
    let mut s = Schema::new(db.dialect());
    for table in ["safe_links", "safe_users", "safe_teams"] {
        s.drop_if_exists(table);
    }
    s.create("safe_users", |t| {
        t.id();
    });
    s.create("safe_teams", |t| {
        t.id();
    });
    s.create("safe_links", |t| {
        t.foreign_id("member_id").constrained_to("safe_users");
        t.foreign_id("team_id").constrained_to("safe_teams");
        t.primary(&["member_id", "team_id"]);
    });
    for sql in s.into_statements() {
        db.execute(&sql, none()).await.unwrap();
    }
    for table in ["safe_users", "safe_teams"] {
        db.table(table).insert(&json!({ "id": 1 })).await.unwrap();
    }
    let attach = || {
        let db = db.clone();
        chyabrung::tokio::spawn(async move { db.scope(async { Member { id: 1, teams: vec![] }.teams().attach(1).await }).await })
    };
    let all: Vec<_> = (0..20).map(|_| attach()).collect();
    for one in all {
        one.await.unwrap().unwrap();
    }
    assert_eq!(db.table("safe_links").count().await.unwrap(), 1);
    if db.dialect() != Dialect::Sqlite {
        let e = db.scope(async { Member { id: 1, teams: vec![] }.teams().attach(99).await }).await.unwrap_err();
        assert_eq!(e.status(), 409, "a team that does not exist is an error");
    }
}

fn none() -> Vec<Value> {
    vec![]
}

async fn reset(db: &Db) {
    for t in ["safe_notes", "safe_counts"] {
        db.execute(&format!("DROP TABLE IF EXISTS {t}"), none()).await.unwrap();
    }
    let id = match db.dialect() {
        Dialect::Sqlite => "INTEGER PRIMARY KEY AUTOINCREMENT",
        Dialect::Postgres => "BIGSERIAL PRIMARY KEY",
        Dialect::MySql => "BIGINT AUTO_INCREMENT PRIMARY KEY",
    };
    db.execute(&format!("CREATE TABLE safe_notes (id {id}, tenant_id VARCHAR(20) NOT NULL, title VARCHAR(50) NOT NULL UNIQUE, deleted_at VARCHAR(40) NULL)"), none())
        .await
        .unwrap();
}

fn tenant(id: &str) -> Tenant {
    serde_json::from_value(json!({ "id": id, "slug": id, "name": id })).unwrap()
}

async fn titles(db: &Db) -> Vec<String> {
    db.table("safe_notes").order_by("title").pluck("title").await.unwrap()
}

async fn conditions_hold(db: &Db) {
    reset(db).await;
    let rows = [json!({"tenant_id": "a", "title": "a1"}), json!({"tenant_id": "a", "title": "a2"}), json!({"tenant_id": "b", "title": "b1"})];
    db.table("safe_notes").insert_many(&rows).await.unwrap();
    db.table("safe_notes").where_("title", "a2").update(&json!({"deleted_at": "2026-01-01"})).await.unwrap();

    // Deleted rows stay hidden after `or_where`.
    let found = Note::on(db).where_("title", "a1").or_where("title", "a2").get().await.unwrap();
    assert_eq!(found.iter().map(|n| n.title.as_str()).collect::<Vec<_>>(), ["a1"]);
    let b1: i64 = db.table("safe_notes").where_("title", "b1").pluck("id").await.unwrap()[0];
    let found = Note::on(db).where_("title", "a1").or_where("title", "zz").find(b1).await;
    assert!(found.is_err(), "find returns the row asked for, or nothing");

    // One tenant never reaches another's rows.
    let a = TenantDb::scoped(db.clone(), tenant("a"));
    let q = || a.table("safe_notes").where_("title", "zz").or_where("title", "b1");
    assert_eq!(q().count().await.unwrap(), 0);
    assert_eq!(q().update(&json!({"title": "stolen"})).await.unwrap(), 0);
    assert_eq!(q().delete().await.unwrap(), 0);
    a.insert("safe_notes", &json!({"title": "a3", "tenant_id": "b"})).await.unwrap();
    a.table("safe_notes").insert(&json!({"title": "a4"})).await.unwrap();
    a.table("safe_notes").where_("title", "a4").update(&json!({"title": "a5", "tenant_id": "b"})).await.unwrap();
    assert_eq!(a.table("safe_notes").count().await.unwrap(), 4);
    let upsert = a.table("safe_notes").upsert(&[json!({"title": "b1", "deleted_at": "x"})], &["title"], &["deleted_at"]).await;
    assert!(upsert.is_err(), "an upsert could change another tenant's row");
    assert_eq!(titles(db).await, ["a1", "a2", "a3", "a5", "b1"]);

    // `limit` and `order_by` count for writes.
    let changed = db.table("safe_notes").order_by_desc("title").limit(1).update(&json!({"title": "c1"})).await.unwrap();
    assert_eq!((changed, titles(db).await), (1, ["a1", "a2", "a3", "a5", "c1"].map(String::from).to_vec()));
    assert_eq!(db.table("safe_notes").order_by("title").limit(2).delete().await.unwrap(), 2);
    assert_eq!(titles(db).await, ["a3", "a5", "c1"]);

    let page = db.table("safe_notes").order_by("id").paginate::<serde_json::Value>(i64::MAX as _, 15).await.unwrap();
    assert!(page.data.is_empty(), "a huge page number is an empty page");
}

async fn limits_hold(db: &Db) {
    for table in ["cache", "cache_locks"] {
        db.execute(&format!("DROP TABLE IF EXISTS {table}"), none()).await.unwrap();
    }
    db.execute("DROP TABLE IF EXISTS chy_migrations", none()).await.unwrap();
    mod cache_tables {
        chyabrung::db::cache::tables!();
    }
    Migrator::new().add("001_cache", cache_tables::up, cache_tables::down).run(db).await.unwrap();
    let store = CacheStore::from(DatabaseStore::new().on(db));
    let mut hits = tokio::task::JoinSet::new();
    for _ in 0..60 {
        let store = store.clone();
        hits.spawn(async move { limited(store).await });
    }
    let allowed = hits.join_all().await.into_iter().filter(|ok| *ok).count();
    assert_eq!(allowed, 40, "requests at the same moment all count");
}

async fn limited(store: CacheStore) -> bool {
    let req = Request::new(Default::default());
    let next: Next = Box::new(|_| Box::pin(async { "ok".into_response() }));
    Throttle::per_day(40).bucket("safe").global().store(store).handle(req, next).await.status() == 200
}

async fn migrations_run_once(db: &Db) {
    fn up(s: &mut Schema) {
        s.create("safe_counts", |t| {
            t.id();
        });
    }
    fn fill(s: &mut Schema) {
        s.raw("INSERT INTO safe_counts (id) SELECT COALESCE(MAX(id), 0) + 1 FROM safe_counts");
    }
    fn nothing(_: &mut Schema) {}
    db.execute("DROP TABLE IF EXISTS chy_migrations", none()).await.unwrap();
    db.execute("DROP TABLE IF EXISTS safe_counts", none()).await.unwrap();
    let mut servers = tokio::task::JoinSet::new();
    for _ in 0..5 {
        let db = db.clone();
        servers.spawn(async move { Migrator::new().add("001_create", up, nothing).add("002_fill", fill, nothing).run(&db).await.unwrap().len() });
    }
    let ran: usize = servers.join_all().await.into_iter().sum();
    assert_eq!(ran, 2, "each migration ran on one server");
    assert_eq!(db.table("safe_counts").count().await.unwrap(), 1);
}

async fn scenario(db: Db) {
    conditions_hold(&db).await;
    limits_hold(&db).await;
    migrations_run_once(&db).await;
    links_are_made_once(&db).await;
}

#[tokio::test]
async fn on_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}/app.db", dir.path().display()).replace('\\', "/");
    let db = Db::connect(&url).await.unwrap();
    scenario(db.clone()).await;
    db.close().await;
}

#[tokio::test]
async fn on_servers() {
    for var in ["CHY_TEST_POSTGRES_URL", "CHY_TEST_MYSQL_URL"] {
        match std::env::var(var) {
            Ok(url) => scenario(Db::connect(&url).await.unwrap()).await,
            Err(_) => eprintln!("skipped: set {var} to run against that server"),
        }
    }
}
