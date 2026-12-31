//! Changing tables in migrations, and transactions inside transactions. Always
//! run on SQLite; also on real servers when `CHY_TEST_POSTGRES_URL` /
//! `CHY_TEST_MYSQL_URL` are set (the tables `s_*` are dropped and recreated).

use chyabrung_db::*;
use serde_json::{json, Value as Json};

async fn databases() -> Vec<Db> {
    let mut all = vec![Db::memory().await.unwrap()];
    for (name, on) in [("CHY_TEST_POSTGRES_URL", cfg!(feature = "postgres")), ("CHY_TEST_MYSQL_URL", cfg!(feature = "mysql"))] {
        match std::env::var(name) {
            Ok(url) if on => all.push(Db::connect(&url).await.unwrap()),
            _ => eprintln!("skipped: set {name}"),
        }
    }
    all
}

fn nothing(_: &mut Schema) {}

async fn migrate(db: &Db, name: &str, up: fn(&mut Schema)) -> chyabrung_core::Result<()> {
    Migrator::new().add(name, up, nothing).command(db, "run").await
}

async fn forget(db: &Db, names: &[&str]) {
    let _ = db.table("chy_migrations").where_in("migration", names.iter().copied()).delete().await;
}

#[tokio::test]
async fn columns_change_and_keep_their_rows() {
    for db in databases().await {
        forget(&db, &["s_1", "s_2", "s_3", "s_4"]).await;
        migrate(&db, "s_1", |s| {
            s.drop_if_exists("s_posts");
            s.create("s_posts", |t| {
                t.id();
                t.string_len("title", 20).index();
                t.string("slug").unique();
                t.string("views").default("0");
                t.integer("place").default(1);
                t.index_on(&["title", "place"]);
            });
        })
        .await
        .unwrap();
        db.table("s_posts").insert(&json!({ "title": "One", "slug": "one", "views": "12" })).await.unwrap();

        migrate(&db, "s_2", |s| {
            s.alter("s_posts", |t| {
                t.rename_column("place", "position");
                t.string_len("title", 200).nullable().change();
                t.big_integer("views").default(5).change();
                t.string_len("slug", 100).default("none").change();
            });
        })
        .await
        .unwrap();
        let row: Json = db.table("s_posts").first().await.unwrap().unwrap();
        assert_eq!((&row["title"], &row["views"], &row["position"]), (&json!("One"), &json!(12), &json!(1)), "{:?}", db.dialect());
        db.table("s_posts").insert(&json!({ "title": null, "slug": "two" })).await.unwrap();
        assert_eq!(db.table("s_posts").where_("slug", "two").pluck::<i64>("views").await.unwrap(), [5], "the new default");
        let again = db.table("s_posts").insert(&json!({ "title": "x", "slug": "two" })).await.unwrap_err();
        assert_eq!(again.status(), 409, "the unique index is still there");

        // Also when a column has several indexes, and an old name in one of them.
        migrate(&db, "s_3", |s| {
            s.alter("s_posts", |t| {
                t.drop_column("position");
                t.drop_column("title");
            })
        })
        .await
        .unwrap();
        let row: Json = db.table("s_posts").first().await.unwrap().unwrap();
        assert!(row.get("title").is_none() && row.get("position").is_none());

        migrate(&db, "s_4", |s| s.drop("s_posts")).await.unwrap();
    }
}

#[tokio::test]
async fn primary_keys_of_every_kind() {
    for db in databases().await {
        forget(&db, &["s_5"]).await;
        migrate(&db, "s_5", |s| {
            for table in ["s_role_user", "s_files"] {
                s.drop_if_exists(table);
            }
            s.create("s_files", |t| {
                t.uuid("id").primary();
                t.string("name");
            });
            s.create("s_role_user", |t| {
                t.foreign_id("user_id");
                t.foreign_id("role_id");
                t.primary(&["user_id", "role_id"]);
            });
        })
        .await
        .unwrap();
        let id = "0190a8e2-0000-7000-8000-000000000001";
        db.table("s_files").insert(&json!({ "id": id, "name": "a" })).await.unwrap();
        assert_eq!(db.table("s_files").insert(&json!({ "id": id, "name": "b" })).await.unwrap_err().status(), 409);
        let link = json!({ "user_id": 1, "role_id": 2 });
        db.table("s_role_user").insert(&link).await.unwrap();
        db.table("s_role_user").insert(&json!({ "user_id": 1, "role_id": 3 })).await.unwrap();
        assert_eq!(db.table("s_role_user").insert(&link).await.unwrap_err().status(), 409);
    }
}

async fn names(db: &Db) -> Vec<String> {
    db.table("s_names").order_by("name").pluck("name").await.unwrap()
}

async fn add(db: &Db, name: &str) -> chyabrung_core::Result<()> {
    db.table("s_names").insert(&json!({ "name": name })).await.map(|_| ())
}

#[tokio::test]
async fn transactions_inside_transactions() {
    for db in databases().await {
        db.execute_script("DROP TABLE IF EXISTS s_names").await.unwrap();
        db.execute_script("CREATE TABLE s_names (name VARCHAR(50) PRIMARY KEY)").await.unwrap();

        // An error inside undoes only that part, also one of the database.
        db.transaction(|tx| async move {
            add(&tx, "a").await?;
            let inner = tx.transaction(|tx| async move {
                add(&tx, "b").await?;
                add(&tx, "a").await
            });
            assert_eq!(inner.await.unwrap_err().status(), 409);
            tx.transaction(|tx| async move {
                add(&tx, "c").await?;
                tx.transaction(|tx| async move { add(&tx, "d").await }).await
            })
            .await
        })
        .await
        .unwrap();
        assert_eq!(names(&db).await, ["a", "c", "d"], "{:?}", db.dialect());

        // The outer one decides in the end.
        let outer: chyabrung_core::Result<()> = db
            .transaction(|tx| async move {
                tx.transaction(|tx| async move { add(&tx, "e").await }).await?;
                Err(chyabrung_core::Error::bad_request("no"))
            })
            .await;
        assert!(outer.is_err());
        assert_eq!(names(&db).await, ["a", "c", "d"]);

        // Dropped halfway: undone, whether a statement or the commit is next.
        let tx = db.begin().await.unwrap();
        let inner = tx.begin().await.unwrap();
        let innermost = inner.begin().await.unwrap();
        add(&innermost, "f").await.unwrap();
        drop(inner);
        drop(innermost);
        assert_eq!(names(&tx).await, ["a", "c", "d"]);
        let inner = tx.begin().await.unwrap();
        add(&inner, "g").await.unwrap();
        drop(inner);
        tx.commit().await.unwrap();
        assert_eq!(names(&db).await, ["a", "c", "d"]);

        // One that ended with its parent can't be committed any more.
        let tx = db.begin().await.unwrap();
        let first = tx.begin().await.unwrap();
        let second = tx.begin().await.unwrap();
        first.commit().await.unwrap();
        assert!(second.commit().await.unwrap_err().message().contains("already finished"));
        tx.rollback().await.unwrap();
    }
}

/// `chy db:migrate` changes the tables while the app runs.
#[tokio::test]
async fn a_running_app_keeps_reading_a_changed_table() {
    let dir = tempfile::tempdir().unwrap();
    let mut urls = vec![format!("sqlite://{}/app.sqlite", dir.path().display())];
    urls.extend(["CHY_TEST_POSTGRES_URL", "CHY_TEST_MYSQL_URL"].iter().filter_map(|name| std::env::var(name).ok()));
    for url in urls {
        let one = DbOptions { max_connections: 1, ..Default::default() };
        let app = Db::connect_with(&url, one).await.unwrap();
        let other = Db::connect(&url).await.unwrap();
        for sql in ["DROP TABLE IF EXISTS s_live", "CREATE TABLE s_live (id INTEGER, old INTEGER, name VARCHAR(20))", "INSERT INTO s_live VALUES (1, 2, 'a')"] {
            other.execute_script(sql).await.unwrap();
        }
        let read = || async { app.table("s_live").get_json().await };
        for _ in 0..3 {
            assert_eq!(read().await.unwrap(), [json!({ "id": 1, "old": 2, "name": "a" })]);
        }
        other.execute_script("ALTER TABLE s_live DROP COLUMN old").await.unwrap();
        assert_eq!(read().await.unwrap(), [json!({ "id": 1, "name": "a" })], "{:?}", app.dialect());
        other.execute_script("ALTER TABLE s_live ADD COLUMN extra INTEGER").await.unwrap();
        assert_eq!(read().await.unwrap(), [json!({ "id": 1, "name": "a", "extra": null })], "{:?}", app.dialect());
        app.close().await;
        other.close().await;
    }
}
