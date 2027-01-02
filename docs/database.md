# Database

Chyabrung's database layer uses SQLx's native driver for each database:
**PostgreSQL**, **MySQL** and **SQLite**. The same query-builder and model
code runs on all three. Enable drivers with the `postgres`, `mysql` and
`sqlite` features. New apps use PostgreSQL.

## Connecting

```rust
let db = Db::connect_env().await;                  // DB_* / DATABASE_URL in .env; never panics (queries return 503 if down)
let db = Db::try_connect_env().await?;             // same, but returns the error
let db = Db::connect("postgres://user:pass@localhost/app").await?;
let db = Db::connect_with(url, DbOptions { max_connections: 20, ..Default::default() }).await?;
let db = Db::memory().await?;                      // in-memory SQLite

App::new().state(db)                               // then State<Db> in handlers
```

`Db` is a cloneable handle to a connection pool. `sqlite://app.db` creates
the file if needed. For SQLx queries the builder can't express, use the
native pool: `db.pg_pool()`, `db.mysql_pool()` or `db.sqlite_pool()`.

## Column types

Values map as follows:

| database type | Rust field |
|---------------|------------|
| integers (incl. MySQL unsigned) | `i64`, `i32`, `u32`... |
| floats | `f64`, `f32` |
| `NUMERIC` / `DECIMAL` | `String` (exact on PostgreSQL and MySQL, e.g. `"19.99"`) |
| `BOOLEAN` / `TINYINT(1)` | `bool` |
| `TIMESTAMPTZ` / MySQL `TIMESTAMP` | `Timestamp`, or a `String` in RFC 3339 (`2024-05-01T10:00:00Z`) |
| `DATE` | `Date`, or a `String` |
| `TIMESTAMP` / `DATETIME`, `TIME` | `String` (ISO 8601) |
| `UUID` | `Uuid` or `String` |
| `JSON` / `JSONB` | `serde_json::Value` or any `Deserialize` struct / `Vec` |
| Postgres arrays (`TEXT[]`, `INT4[]`, `NUMERIC[]`...) | `Vec<T>`, or `Vec<Option<T>>` when it can hold `NULL` |
| Postgres `INTERVAL`, `INET`, `CIDR`, `MACADDR`, `TIMETZ`, `BIT` | `String` |
| `BYTEA` / `BLOB` | `Vec<u8>` |

A few PostgreSQL types, such as `MONEY`, `TSVECTOR` and ranges, have no Rust type. They read as
`NULL`, with a warning in the log. Cast them to text in the query: `select_raw("price::text AS price", [])`.

PostgreSQL can hold dates that no Rust date can, such as `infinity` or a year after 9999. They come
as text, so read such a column into a `String`.

SQLite and MariaDB keep JSON as plain text. A field of a model or a struct still gets the parsed
value. Only when you read rows without a type (`get_json()`, or a `serde_json::Value` for the row)
it is a text there.

SQLite has no exact decimals: it keeps `19.10` as the number `19.1`. For money on SQLite, use
a whole number of cents in an `i64`.

On PostgreSQL, Chyabrung reads each table's column types from
`information_schema` and caches them. Bound parameters are then cast
automatically, so plain strings work for `TIMESTAMPTZ`, `UUID`, `JSONB`,
`NUMERIC`, `DATE`, enum and array columns. Call `db.clear_schema_cache()`
after changing tables at runtime. Raw SQL is not cast; write casts yourself
(`?::jsonb`).

## Query builder

```rust
let users: Vec<User> = db.table("users")
    .where_("active", true)
    .where_op("age", ">=", 18)
    .order_by_desc("created_at")
    .limit(20)
    .get()
    .await?;
```

[Query builder](query-builder.md) shows every method: conditions, joins, groups,
subqueries, pages, and adding, changing and deleting rows.

### Raw SQL

```rust
let rows: Vec<(i64, String)> = db.select("SELECT id, name FROM users WHERE id > ?", [10]).await?;
let name: Option<String> = db.select_one("SELECT name FROM users WHERE id = ?", [7]).await?;   // the first row
db.execute("UPDATE users SET active = ? WHERE id = ?", [Value::from(false), Value::from(7)]).await?;
```

Write `?` placeholders. They are converted to `$1, $2...` on PostgreSQL.

## Transactions and locking

```rust
db.transaction(|tx| async move {
    let acct: Account = Account::on(&tx).where_("id", from).lock_for_update().first_or_fail().await?;
    tx.table("accounts").where_("id", from).decrement("balance", amount).await?;
    tx.table("accounts").where_("id", to).increment("balance", amount).await?;
    Ok(())
}).await?;      // commits on Ok, rolls back on Err

let tx = db.begin().await?;   // manual: tx.commit().await? / tx.rollback().await?
```

### A transaction inside a transaction

A function that starts its own transaction also works inside another one. If the inner one
fails, only its own changes are undone, and you decide whether to go on:

```rust
db.transaction(|tx| async move {
    let order = save_order(&tx).await?;
    let bonus = tx.transaction(|tx| async move { add_bonus_points(&tx, order.id).await }).await;
    if let Err(e) = bonus {
        tracing::warn!("no bonus points: {}", e.message());   // the order is still saved
    }
    Ok(())
}).await?;
```

Use this for every statement that may fail. After a failed statement, PostgreSQL saves nothing of
the transaction anymore. If you go on without an inner transaction, `db.transaction` returns an
error at the end, so you know that nothing was saved.

Nothing is final until the outer transaction commits. If that one fails, everything is undone.
Run inner transactions one after another, not at the same time: they share one connection.

## Models

A [model](models.md) is a struct for the rows of one table, and the usual way to work with your data:

```rust
let posts = Post::query().where_("published", true).latest().get().await?;
```

[Relationships](relationships.md) connect models, such as a post and its author.

## Full-text search

Mark the columns to search, create the index once in a migration, then call
`search`. It uses each database's own search engine, not `LIKE`:

```rust
#[model(searchable = ["title", "body"])]
struct Post { id: i64, title: String, body: String, published: bool }

// migration
schema.search_index("posts", &["title", "body"]);   // down: schema.drop_search_index("posts")

// query: best matches first, chains like any other query
let hits = Post::search("drum").where_("published", true).paginate(page, 20).await?;
let rows: Vec<serde_json::Value> = db.table("posts").search(&["title", "body"], "drum").get().await?;
```

| database   | how it searches | what `search_index` creates |
|------------|-----------------|-----------------------------|
| PostgreSQL | `to_tsvector('english', …) @@ websearch_to_tsquery('english', ?)`, ranked by `ts_rank` | a GIN index on the same expression |
| MySQL      | `MATCH (…) AGAINST (? IN NATURAL LANGUAGE MODE)`, ranked by its score | a `FULLTEXT` index |
| SQLite     | FTS5 `MATCH`, ranked by `bm25` | a `posts_fts` FTS5 table (porter stemming) plus triggers that keep it in sync; existing rows are indexed |

- The search term is always a bound parameter. On SQLite, every word is
  quoted so FTS5 operators typed by users (`AND`, `*`, `"`) are plain text,
  and all words must match. PostgreSQL accepts web-style syntax:
  `"snare drum"`, `drum or tabla`, `drum -snare`.
- PostgreSQL and SQLite match word stems (`drums` finds `drum`). MySQL matches
  whole words and ignores words shorter than `innodb_ft_min_token_size` (3).
- An empty or blank term leaves the query unchanged (all rows).
- Soft-deleted rows stay hidden, as in every other query.
- Call `.reorder()` to drop the relevance order, e.g. for `latest()`.
- On SQLite the FTS table is keyed by the integer primary key. Use
  `search_index_by_key` and `search_by_key` if it isn't `id`.
- If you write the migration in SQL, `chyabrung_db::search::index_statements`
  returns the exact statements for a dialect.

## Query log

In development, requests record every SQL statement they run. When a page
fails, the error page lists the queries and their timings, and queries that
repeat or are slow are shown in the terminal ([Performance](performance.md)).
Statements are also logged at `debug` level under the `chyabrung::sql`
target (`RUST_LOG=chyabrung::sql=debug`).

## Testing against real databases

To run the tests of your app on PostgreSQL or MySQL, see
[Testing with a database](testing-database.md#the-same-database-as-in-production).
This part is about the tests of Chyabrung itself. The ORM and search test suites (`crates/framework/tests/orm.rs`, `search.rs`) always run on SQLite.
They also run on real servers when these variables are set:

```sh
CHY_TEST_POSTGRES_URL=postgres://user:pass@localhost/chyabrung_test cargo test -p chyabrung --features full --test orm --test search
CHY_TEST_MYSQL_URL=mysql://user:pass@localhost/chyabrung_test       cargo test -p chyabrung --features full --test orm --test search
```

Use a dedicated database: the tests drop and recreate their tables. CI runs
them against PostgreSQL and MySQL service containers (`.github/workflows/ci.yml`).
