# Testing with a database

Every test gets a new, empty database, so tests never see each other's rows and never touch
the ones you develop with.

```rust
use chyabrung_testing::{test_db_with, TestClient};

#[chyabrung::test]
async fn deleting_a_post() {
    let db = test_db_with(&my_app::migrator().unwrap()).await;   // with your tables
    let post = Post::factory().create(&db).await.unwrap().remove(0);

    let c = TestClient::new(my_app::app(db.clone(), Key::generate()));
    c.delete(&format!("/api/posts/{}", post.id)).send().await.assert_ok();

    assert_eq!(Post::on(&db).count().await.unwrap(), 0);
}
```

`test_db()` gives a database without tables. [Factories](factories.md) fill it with fake data.

## The same database as in production

Without a setting, tests use SQLite in memory: fast, and nothing to install. But your app
probably runs on PostgreSQL, which is stricter and can do things SQLite can't. Name your
server in `.env`, and the same tests run there:

```dotenv
TEST_DATABASE_URL=postgres://postgres:secret@localhost:5432/postgres
```

MySQL works too: `mysql://root:secret@localhost:3306/mysql`.

For every test, Chyabrung makes a new database on that server, named `chy_test_...`, and
deletes it when the test ends, also when it fails. The database in the address is only used
to connect: its tables are not touched. The user must be allowed to create databases.

The server must be PostgreSQL 13 or newer. If a test is stopped halfway, its database is
deleted by a later run.

| | SQLite | PostgreSQL, MySQL |
|---|---|---|
| Setup | none | `TEST_DATABASE_URL` |
| Speed | fastest | up to a second or two more for each test |
| Finds | mistakes in your code | also mistakes only that database notices |

A good habit: run on SQLite while you write, and on your real kind of database before you
deploy.

```sh
TEST_DATABASE_URL=postgres://postgres:secret@localhost/postgres chy test
```

In PowerShell, set it first: `$env:TEST_DATABASE_URL = "postgres://..."`.

## A test for one kind of database

`test_db_on(url)` gives a new database on this server, whatever `TEST_DATABASE_URL` says:

```rust
use chyabrung_testing::test_db_on;

#[chyabrung::test]
async fn postgres_only() {
    let db = test_db_on("postgres://postgres:secret@localhost/postgres").await;
    my_app::migrator().unwrap().run(&db).await.unwrap();
}
```

## On GitHub

```yaml
services:
  postgres:
    image: postgres:17
    env:
      POSTGRES_PASSWORD: secret
    ports: ["5432:5432"]
    options: --health-cmd pg_isready --health-interval 5s --health-retries 10
env:
  TEST_DATABASE_URL: postgres://postgres:secret@localhost:5432/postgres
```

## Too many connections?

Each test opens up to 5 connections. If the server has too few, run fewer tests at once:

```sh
chy test -- --test-threads=4
```
