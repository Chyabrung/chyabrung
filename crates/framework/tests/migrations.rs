//! `migrations!()`: `migrations/*.rs` files with `up` / `down`.

use chyabrung::db::{Dialect, Migrator, Schema};
use chyabrung::prelude::*;

fn migrator() -> Migrator {
    chyabrung::db::migrations!("tests/fixtures/migrations")
}

async fn tables(db: &Db) -> Vec<String> {
    db.select::<String>("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name", Vec::<Value>::new())
        .await
        .unwrap()
}

#[tokio::test]
async fn migrations_run_in_order() {
    let db = Db::memory().await.unwrap();
    let m = migrator();
    let done = m.run(&db).await.unwrap();
    assert_eq!(done, ["20240101000000_create_users_table", "20240101000001_create_posts_table"]);
    assert_eq!(tables(&db).await, ["chy_migrations", "posts", "users"]);

    // The schema builder's columns work: defaults, foreign key.
    db.execute("INSERT INTO users (name, email) VALUES ('Ann', 'ann@x.io')", Vec::<Value>::new()).await.unwrap();
    db.execute("INSERT INTO posts (user_id, title) VALUES (1, 'Hi')", Vec::<Value>::new()).await.unwrap();
    let published: Vec<bool> = db.select("SELECT published FROM posts", Vec::<Value>::new()).await.unwrap();
    assert_eq!(published, [false]);

    assert!(m.run(&db).await.unwrap().is_empty(), "each migration runs once");
    let rolled = m.rollback(&db).await.unwrap();
    assert_eq!(rolled, ["20240101000001_create_posts_table", "20240101000000_create_users_table"], "one batch, newest first");
    assert_eq!(tables(&db).await, ["chy_migrations"]);
}

#[test]
fn constrained_names_the_table_from_the_column() {
    for (dialect, id, fk) in [
        (Dialect::Sqlite, "INTEGER PRIMARY KEY AUTOINCREMENT", r#""user_id" INTEGER NOT NULL REFERENCES "users" ("id") ON DELETE CASCADE"#),
        (Dialect::Postgres, "BIGSERIAL PRIMARY KEY", r#"FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE"#),
        (Dialect::MySql, "BIGINT AUTO_INCREMENT PRIMARY KEY", "FOREIGN KEY (`user_id`) REFERENCES `users` (`id`) ON DELETE CASCADE"),
    ] {
        let mut s = Schema::new(dialect);
        s.create("posts", |t| {
            t.id();
            t.foreign_id("user_id").constrained().cascade_on_delete();
            t.foreign_id("category_id").constrained();
        });
        let sql = s.statements().join("\n");
        assert!(sql.contains(id), "{dialect:?}: {sql}");
        assert!(sql.contains(fk), "{dialect:?}: {sql}");
        assert!(sql.contains("categories"), "{dialect:?}: category_id -> categories: {sql}");
    }
}

#[tokio::test]
async fn fresh_drops_every_table_and_refresh_runs_down() {
    let db = Db::memory().await.unwrap();
    let m = migrator();
    m.run(&db).await.unwrap();
    db.execute_script(
        "INSERT INTO users (name, email) VALUES ('Ann', 'ann@x.io');
         INSERT INTO posts (user_id, title) VALUES (1, 'Hi');
         CREATE TABLE by_hand (id INTEGER PRIMARY KEY AUTOINCREMENT, user_id INTEGER NOT NULL REFERENCES users (id) ON DELETE RESTRICT);
         INSERT INTO by_hand (user_id) VALUES (1);
         CREATE VIEW names AS SELECT name FROM users;
         CREATE VIRTUAL TABLE posts_fts USING fts5(title, content='posts', content_rowid='id');",
    )
    .await
    .unwrap();

    m.command(&db, "refresh").await.unwrap_err();
    m.command(&db, "fresh").await.unwrap();
    assert_eq!(tables(&db).await, ["chy_migrations", "posts", "users"]);
    let on: Vec<i64> = db.select("SELECT foreign_keys FROM pragma_foreign_keys", Vec::<Value>::new()).await.unwrap();
    assert_eq!(on, [1], "foreign keys are on again");

    db.execute("INSERT INTO users (name, email) VALUES ('Ann', 'ann@x.io')", Vec::<Value>::new()).await.unwrap();
    db.execute_script("CREATE TABLE by_hand (id INTEGER)").await.unwrap();
    m.command(&db, "refresh").await.unwrap();
    assert_eq!(tables(&db).await, ["by_hand", "chy_migrations", "posts", "users"], "refresh only undoes migrations");
    let users: Vec<i64> = db.select("SELECT id FROM users", Vec::<Value>::new()).await.unwrap();
    assert!(users.is_empty());
}
