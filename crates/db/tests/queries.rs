//! Queries that must mean the same on every database. Always run on SQLite;
//! also on PostgreSQL when `CHY_TEST_POSTGRES_URL` is set (the tables
//! `q_users` and `q_orders` are dropped and recreated).

use chyabrung_db::*;
use serde_json::{json, Value as Json};

async fn databases() -> Vec<Db> {
    let mut all = vec![Db::memory().await.unwrap()];
    match std::env::var("CHY_TEST_POSTGRES_URL") {
        Ok(url) if cfg!(feature = "postgres") => all.push(Db::connect(&url).await.unwrap()),
        _ => eprintln!("skipped: set CHY_TEST_POSTGRES_URL to run against PostgreSQL"),
    }
    all
}

async fn migrate(db: &Db) {
    let mut s = Schema::new(db.dialect());
    s.drop_if_exists("q_orders");
    s.drop_if_exists("q_users");
    s.create("q_users", |t| {
        t.id();
        t.uuid("key");
        t.string("name");
        t.timestamp("created_at");
    });
    s.create("q_orders", |t| {
        t.id();
        t.uuid("user_key");
        t.decimal("total", 10, 2);
    });
    for sql in s.statements() {
        db.execute_script(sql).await.unwrap();
    }
}

const ANA: &str = "0190a8e2-0000-7000-8000-000000000001";
const BEN: &str = "0190a8e2-0000-7000-8000-000000000002";
const DAY: &str = "2026-01-02T03:04:05Z";

async fn names(q: QueryBuilder) -> Vec<String> {
    q.get().await.unwrap()
}

#[tokio::test]
async fn the_same_on_every_database() {
    for db in databases().await {
        // Before its table exists, as when the server starts before `chy db:migrate`.
        let mut s = Schema::new(db.dialect());
        s.drop_if_exists("q_orders");
        s.drop_if_exists("q_users");
        for sql in s.statements() {
            db.execute_script(sql).await.unwrap();
        }
        assert!(db.table("q_users").get_json().await.is_err());
        migrate(&db).await;

        for (key, name) in [(ANA, "Ana"), (BEN, "Ben")] {
            db.table("q_users").insert(&json!({ "key": key, "name": name, "created_at": DAY })).await.unwrap();
        }
        db.table("q_orders").insert(&json!({ "user_key": ANA, "total": "10.10" })).await.unwrap();

        aliases(&db).await;
        unions(&db).await;
        money(&db).await;
        text_numbers(&db).await;
    }
}

async fn aliases(db: &Db) {
    let q = db.table("q_users as u").where_("u.key", ANA).where_op("u.created_at", "<=", "2026-12-31T00:00:00Z");
    assert_eq!(names(q.select(&["u.name"])).await, ["Ana"]);

    let joined = db.table("q_orders as o").join("q_users as u", "u.key", "=", "o.user_key").where_in("u.key", [ANA, BEN]);
    assert_eq!(names(joined.select(&["u.name"])).await, ["Ana"]);

    let count = db.table("q_orders as o").select_raw("COUNT(*)", []).where_column("o.user_key", "=", "u.key").where_("o.user_key", ANA);
    let rows: Vec<Json> = db.table("q_users as u").select_sub(count, "orders").order_by("u.id").get().await.unwrap();
    assert_eq!((&rows[0]["name"], &rows[0]["orders"], &rows[1]["orders"]), (&json!("Ana"), &json!(1), &json!(0)));

    if db.dialect() == Dialect::Postgres {
        let q = db.table("public.q_users").where_("key", BEN).where_("public.q_users.created_at", DAY);
        assert_eq!(names(q.select(&["name"])).await, ["Ben"]);
    }
}

async fn unions(db: &Db) {
    let one = |name: &str| db.table("q_users").select(&["name"]).where_("name", name);
    let newest = db.table("q_users").select(&["name"]).order_by_desc("id").limit(1);
    assert_eq!(names(one("Ana").union(newest).order_by("name")).await, ["Ana", "Ben"]);
    let first = db.table("q_users").select(&["name"]).order_by("id").limit(1);
    assert_eq!(names(one("Ana").union(first)).await, ["Ana"]);
    let nested = one("nobody").union(one("Ana").union(one("Ben"))).order_by("name");
    assert_eq!(nested.count().await.unwrap(), 2);
    assert_eq!(names(nested).await, ["Ana", "Ben"]);
}

async fn money(db: &Db) {
    let order = db.table("q_orders").where_("user_key", ANA);
    order.increment("total", "0.20").await.unwrap();
    order.decrement("total", "0.10").await.unwrap();
    order.increment("total", 1).await.unwrap();
    let total: f64 = order.sum("total").await.unwrap();
    assert!((total - 11.2).abs() < 1e-9, "{total}");
}

async fn text_numbers(db: &Db) {
    let ana = db.table("q_users").where_("name", "Ana").first::<Json>().await.unwrap().unwrap();
    let id = ana["id"].to_string();
    assert_eq!(names(db.table("q_users").select(&["name"]).where_("id", id.as_str())).await, ["Ana"]);
    assert_eq!(names(db.table("q_users").select(&["name"]).where_in("id", [id.as_str()])).await, ["Ana"]);
}

#[tokio::test]
async fn large_unsigned_numbers_are_read_back() {
    let db = Db::memory().await.unwrap();
    db.execute_script("CREATE TABLE q_big (n TEXT)").await.unwrap();
    db.table("q_big").insert(&json!({ "n": u64::MAX })).await.unwrap();
    assert_eq!(db.table("q_big").pluck::<u64>("n").await.unwrap(), [u64::MAX]);
    assert!(db.table("q_big").pluck::<i64>("n").await.is_err());
}

#[tokio::test]
async fn sqlite_transactions_wait_for_each_other() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::connect(&format!("sqlite://{}/app.sqlite", dir.path().display())).await.unwrap();
    db.execute_script("CREATE TABLE q_counters (id INTEGER PRIMARY KEY, n INTEGER); INSERT INTO q_counters VALUES (1, 0)").await.unwrap();
    let add = || {
        let db = db.clone();
        tokio::spawn(async move {
            db.transaction(|tx| async move {
                let n: Vec<i64> = tx.table("q_counters").pluck("n").await?;
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                tx.table("q_counters").where_("id", 1).update(&json!({ "n": n[0] + 1 })).await?;
                Ok(())
            })
            .await
        })
    };
    let all: Vec<_> = (0..5).map(|_| add()).collect();
    for one in all {
        one.await.unwrap().unwrap();
    }
    assert_eq!(db.table("q_counters").pluck::<i64>("n").await.unwrap(), [5]);
    db.close().await;
}
