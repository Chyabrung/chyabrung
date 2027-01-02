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

/// Also on servers without `RENAME COLUMN`: the column keeps all it had.
#[tokio::test]
async fn a_renamed_column_keeps_its_definition() {
    for db in databases().await {
        forget(&db, &["n_1", "n_2", "n_3"]).await;
        migrate(&db, "n_1", |s| {
            s.drop_if_exists("s_names");
            s.create("s_names", |t| {
                t.id();
                t.json("data").nullable();
                t.string_len("label", 30).default("it's, a `b`");
                t.decimal("price", 12, 3).default(1);
            });
        })
        .await
        .unwrap();
        db.table("s_names").insert(&json!({ "data": { "a": 1 }, "price": "2.125" })).await.unwrap();
        migrate(&db, "n_2", |s| {
            s.alter("s_names", |t| {
                t.rename_column("data", "extra");
                t.rename_column("label", "title");
                t.rename_column("price", "cost");
            });
        })
        .await
        .unwrap();
        db.table("s_names").insert(&json!({ "extra": null })).await.unwrap();
        let rows: Vec<Json> = db.table("s_names").order_by("id").get().await.unwrap();
        assert!(rows.iter().all(|row| row["title"] == "it's, a `b`"), "{rows:?}");
        assert!(rows[0]["cost"].to_string().contains("2.125") && !rows[0]["extra"].is_null() && rows[1]["extra"].is_null(), "{rows:?}");
        if db.dialect() != Dialect::Sqlite {
            assert!(db.table("s_names").insert(&json!({ "title": "x".repeat(31) })).await.is_err(), "the length is gone");
            assert!(db.execute("INSERT INTO s_names (extra) VALUES ('{')", Vec::<Value>::new()).await.is_err(), "any text is JSON now");
        }
        assert!(migrate(&db, "n_3", |s| s.alter("s_names", |t| t.rename_column("nowhere", "x"))).await.is_err());
    }
}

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

async fn orphan(db: &Db) -> chyabrung_core::Result<()> {
    db.table("s_pens").insert(&json!({ "owner_id": 999 })).await.map(|_| ())
}

#[tokio::test]
async fn foreign_keys_stay_change_and_go() {
    for db in databases().await {
        let on = db.dialect();
        forget(&db, &["f_1", "f_2", "f_3", "f_4", "f_5", "f_6"]).await;
        migrate(&db, "f_1", |s| {
            s.drop_if_exists("s_pens");
            s.drop_if_exists("s_owners");
            s.create("s_owners", |t| {
                t.id();
                t.string("name").default("x");
            });
            s.create("s_pens", |t| {
                t.id();
                t.foreign_id("owner_id").constrained_to("s_owners").cascade_on_delete();
                t.index_on(&["owner_id", "id"]);
            });
        })
        .await
        .unwrap();
        let owner = db.table("s_owners").insert_get_id(&json!({ "name": "Ann" })).await.unwrap();
        db.table("s_pens").insert(&json!({ "owner_id": owner })).await.unwrap();
        assert!(orphan(&db).await.is_err());

        // Changing something else keeps the key, with what it does on delete.
        migrate(&db, "f_2", |s| {
            s.alter("s_pens", |t| {
                t.foreign_id("owner_id").nullable().change();
            });
        })
        .await
        .unwrap();
        assert!(orphan(&db).await.is_err(), "{on:?}: the key is still there");

        // Another key replaces the old one, which would delete the row.
        migrate(&db, "f_3", |s| {
            s.alter("s_pens", |t| {
                t.foreign_id("owner_id").nullable().constrained_to("s_owners").null_on_delete().change();
            });
        })
        .await
        .unwrap();
        assert!(orphan(&db).await.is_err());
        db.table("s_owners").where_("id", owner).delete().await.unwrap();
        let pens: Vec<Json> = db.table("s_pens").get_json().await.unwrap();
        assert_eq!((pens.len(), &pens[0]["owner_id"]), (1, &Json::Null), "{on:?}");

        migrate(&db, "f_4", |s| s.alter("s_pens", |t| t.drop_foreign("owner_id"))).await.unwrap();
        orphan(&db).await.unwrap();
        db.table("s_pens").insert(&json!({ "owner_id": null })).await.unwrap();
        let again = migrate(&db, "f_5", |s| s.alter("s_pens", |t| t.drop_foreign("owner_id"))).await.unwrap_err();
        assert!(again.message().contains("has no foreign key"), "{on:?}: {}", again.message());

        // SQLite can't do this with rows in the table, and says what to do instead.
        db.table("s_pens").update(&json!({ "owner_id": null })).await.unwrap();
        let owner = db.table("s_owners").insert_get_id(&json!({ "name": "Bo" })).await.unwrap();
        assert!(owner > 0);
        let both = migrate(&db, "f_6", |s| {
            s.alter("s_pens", |t| {
                t.foreign_id("second_id").constrained_to("s_owners").default(2);
            });
        })
        .await;
        match on {
            Dialect::Sqlite => assert!(both.unwrap_err().message().contains("write `.nullable()` instead")),
            _ => both.unwrap(),
        }
        db.execute_script("DROP TABLE s_pens").await.unwrap();
        db.execute_script("DROP TABLE s_owners").await.unwrap();
    }
}

#[tokio::test]
async fn indexes_follow_new_names_and_can_be_dropped() {
    for db in databases().await {
        let on = db.dialect();
        forget(&db, &["i_1", "i_2", "i_3", "i_4", "i_5", "i_6", "i_7"]).await;
        migrate(&db, "i_1", |s| {
            for table in ["s_tags", "s_labels"] {
                s.drop_if_exists(table);
            }
            s.create("s_tags", |t| {
                t.id();
                t.string("nick").index();
                t.string("slug").unique();
                t.string("old").default("x");
                t.unique_on(&["nick", "slug"]);
            });
        })
        .await
        .unwrap();
        db.table("s_tags").insert(&json!({ "nick": "a", "slug": "a" })).await.unwrap();

        // The same names again, after the first ones moved away.
        migrate(&db, "i_2", |s| {
            s.alter("s_tags", |t| {
                t.rename_column("nick", "title");
                t.rename_column("slug", "path");
            });
            s.alter("s_tags", |t| {
                t.string("nick").nullable().index();
                t.string("slug").nullable().unique();
                t.unique_on(&["nick", "slug"]);
            });
        })
        .await
        .unwrap();
        let taken = json!({ "title": "b", "path": "a" });
        assert_eq!(db.table("s_tags").insert(&taken).await.unwrap_err().status(), 409, "{on:?}");

        migrate(&db, "i_3", |s| {
            s.rename("s_tags", "s_labels");
            s.create("s_tags", |t| {
                t.id();
                t.string("nick").index();
                t.string("path").unique();
                t.unique_on(&["nick", "path"]);
            });
        })
        .await
        .unwrap();

        // Found by their columns, whatever the database calls them.
        migrate(&db, "i_4", |s| {
            s.alter("s_labels", |t| {
                t.drop_unique(&["path"]);
                t.drop_unique(&["title", "path"]);
                t.drop_index(&["title"]);
            });
        })
        .await
        .unwrap();
        db.table("s_labels").insert(&json!({ "title": "a", "path": "a" })).await.unwrap();
        let again = migrate(&db, "i_5", |s| s.alter("s_labels", |t| t.drop_index(&["title"]))).await.unwrap_err();
        assert!(again.message().contains("has no index over the columns"), "{on:?}: {}", again.message());

        // Dropped and added again in one go: a new column.
        migrate(&db, "i_6", |s| {
            s.alter("s_labels", |t| {
                t.drop_column("old");
                t.integer("old").default(7);
            });
        })
        .await
        .unwrap();
        assert_eq!(db.table("s_labels").pluck::<i64>("old").await.unwrap(), [7, 7], "{on:?}");

        migrate(&db, "i_7", |s| {
            s.create("s_notes", |t| {
                t.id();
                t.text("body").default("it's");
                t.json("meta").default("{}");
            });
            s.drop("s_notes");
            s.drop("s_labels");
            s.drop("s_tags");
        })
        .await
        .unwrap();
    }
}

struct Ids;

#[async_trait::async_trait]
impl Seeder for Ids {
    async fn run(&self, db: &Db) -> chyabrung_core::Result<()> {
        db.table("s_kinds").upsert(&[json!({ "id": 1, "name": "a" }), json!({ "id": 2, "name": "b" })], &["id"], &["name"]).await.map(|_| ())
    }
}

#[tokio::test]
async fn rows_after_a_seeder_get_a_free_id() {
    for db in databases().await {
        forget(&db, &["k_1"]).await;
        migrate(&db, "k_1", |s| {
            s.drop_if_exists("s_kinds");
            s.create("s_kinds", |t| {
                t.id();
                t.string("name");
            });
        })
        .await
        .unwrap();
        run_seeders(&db, &[&Ids]).await.unwrap();
        for expected in [3, 4] {
            assert_eq!(db.table("s_kinds").insert_get_id(&json!({ "name": "c" })).await.unwrap(), expected, "{:?}", db.dialect());
            run_seeders(&db, &[&Ids]).await.unwrap();
        }
        // The counter never goes back to an id that was used before.
        db.table("s_kinds").where_("id", 4).delete().await.unwrap();
        run_seeders(&db, &[&Ids]).await.unwrap();
        assert_eq!(db.table("s_kinds").insert_get_id(&json!({ "name": "d" })).await.unwrap(), 5);
        db.execute_script("DROP TABLE s_kinds").await.unwrap();
    }
}

/// Seeding looks at every table, also one that somebody else is dropping.
#[tokio::test]
async fn seeding_while_tables_come_and_go() {
    for db in databases().await.into_iter().filter(|db| db.dialect() == Dialect::Postgres) {
        let other = db.clone();
        let churn = tokio::spawn(async move {
            for _ in 0..150 {
                other.execute_script("CREATE TABLE s_gone (id BIGSERIAL PRIMARY KEY)").await.unwrap();
                other.execute_script("DROP TABLE s_gone").await.unwrap();
            }
        });
        while !churn.is_finished() {
            run_seeders(&db, &[]).await.unwrap();
        }
        churn.await.unwrap();
        db.transaction(|tx| async move { run_seeders(&tx, &[]).await }).await.unwrap();
    }
}

#[test]
fn emails_and_slugs_never_repeat() {
    let mut seen = std::collections::HashSet::new();
    for _ in 0..2_000 {
        let mut fake = Faker::new();
        for _ in 0..3 {
            assert!(seen.insert(fake.slug()) && seen.insert(fake.email()));
        }
    }
    let three = |seed| {
        let mut fake = Faker::seeded(seed);
        [fake.slug(), fake.email(), fake.slug()]
    };
    assert_eq!(three(4), three(4));
    assert_ne!(three(4), three(5));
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
