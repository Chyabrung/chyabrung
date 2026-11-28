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
        (Dialect::Sqlite, "INTEGER PRIMARY KEY AUTOINCREMENT", r#"FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE"#),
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
