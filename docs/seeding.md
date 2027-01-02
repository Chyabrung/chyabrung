# Seeding

Seeding fills the database with rows to start with: categories every shop needs, or fake
users to try out your pages.

```sh
chy db:seed
```

This runs the `.sql` files in `database/seeds`, in the order of their names, and then
`src/bin/seed.rs` if you have one. To start over with a clean database:

```sh
chy db:fresh
chy db:seed
```

`db:fresh` deletes everything in the database.

## With SQL

For a few fixed rows, SQL is the shortest way:

```sh
chy make:seeder categories        # makes database/seeds/categories.sql
```

```sql
INSERT INTO categories (id, name) VALUES
    (1, 'Drums'),
    (2, 'Flutes')
ON CONFLICT (id) DO NOTHING;
```

`chy db:seed` runs every file each time, so write them so that a second run does no harm.
`ON CONFLICT ... DO NOTHING` skips rows that exist. On MySQL, write `INSERT IGNORE INTO`
instead.

You can choose the `id` of a row, as above. After seeding, the next row of your app gets the
next free one.

When a table needs rows of another table, let the names decide the order:
`01_users.sql`, `02_posts.sql`.

## With Rust

A seeder in Rust can use your models and [factories](factories.md). Keep them in a file such
as `src/seeders.rs`, with `pub mod seeders;` in `src/lib.rs`:

```rust
use chyabrung::prelude::*;

pub struct CategorySeeder;

#[async_trait]
impl Seeder for CategorySeeder {
    async fn run(&self, db: &Db) -> Result<()> {
        let rows = [
            json!({ "id": 1, "name": "Drums" }),
            json!({ "id": 2, "name": "Flutes" }),
        ];
        db.table("categories").upsert(&rows, &["id"], &["name"]).await?;    // safe to run again
        Ok(())
    }
}

pub struct DemoSeeder;

#[async_trait]
impl Seeder for DemoSeeder {
    async fn run(&self, db: &Db) -> Result<()> {
        if User::on(db).exists().await? {
            return Ok(());                                                  // only once
        }
        for user in User::factory().count(10).create(db).await? {
            Post::factory().count(3).state(move |post| post.user_id = user.id).create(db).await?;
        }
        Ok(())
    }
}

pub async fn run(db: &Db) -> Result<()> {
    chyabrung::db::run_seeders(db, &[&CategorySeeder, &DemoSeeder]).await
}
```

`run_seeders` runs them in this order, and stops at the first error.

`chy db:seed` starts them from `src/bin/seed.rs`. Write the name of your app in place of
`shop`:

```rust
use chyabrung::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    let db = Db::try_connect_env().await?;
    shop::seeders::run(&db).await
}
```

Your app now has two programs, so tell Cargo which one `cargo run` starts, in `Cargo.toml`:

```toml
[package]
default-run = "shop"
```

### All or nothing

To keep nothing when a seeder fails halfway, run them in a transaction:

```rust
pub async fn run(db: &Db) -> Result<()> {
    db.transaction(|tx| async move {
        chyabrung::db::run_seeders(&tx, &[&CategorySeeder, &DemoSeeder]).await
    }).await
}
```

## In production

`chy db:seed` doesn't ask before it runs in production. Keep fake users out of it:

```rust
pub async fn run(db: &Db) -> Result<()> {
    chyabrung::db::run_seeders(db, &[&CategorySeeder]).await?;
    if chyabrung::config::is_dev() {
        chyabrung::db::run_seeders(db, &[&DemoSeeder]).await?;
    }
    Ok(())
}
```

Rows that your app can't work without, such as a list of countries, can also go into a
[migration](migrations.md) with `schema.raw("INSERT INTO ...")`. Then every database has them.

## In tests

Run a seeder on the test database, or make the rows you need with a
[factory](factories.md):

```rust
#[chyabrung::test]
async fn there_are_two_categories() {
    let db = test_db_with(&migrator().unwrap()).await;
    CategorySeeder.run(&db).await.unwrap();
    assert_eq!(db.table("categories").count().await.unwrap(), 2);
}
```
