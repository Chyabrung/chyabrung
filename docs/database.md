# Database

Chyabrung's database layer uses SQLx's native driver for each database:
**PostgreSQL**, **MySQL** and **SQLite**. The same query-builder and model
code runs on all three. Enable drivers with the `sqlite`, `postgres` and
`mysql` features.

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

Every column type is readable. Values map as follows:

| database type | Rust field |
|---------------|------------|
| integers (incl. MySQL unsigned) | `i64`, `i32`, `u32`... |
| floats | `f64`, `f32` |
| `NUMERIC` / `DECIMAL` | `String` (exact, e.g. `"19.99"`) |
| `BOOLEAN` / `TINYINT(1)` | `bool` |
| `TIMESTAMPTZ` / MySQL `TIMESTAMP` | `String` in RFC 3339 (`2024-05-01T10:00:00Z`) |
| `TIMESTAMP` / `DATETIME`, `DATE`, `TIME` | `String` (ISO 8601) |
| `UUID` | `String` |
| `JSON` / `JSONB` | `serde_json::Value` or any `Deserialize` struct / `Vec` |
| Postgres arrays (`TEXT[]`, `INT4[]`...) | `Vec<T>` |
| `BYTEA` / `BLOB` | `Vec<u8>` |

On PostgreSQL, Chyabrung reads each table's column types from
`information_schema` and caches them. Bound parameters are then cast
automatically, so plain strings work for `TIMESTAMPTZ`, `UUID`, `JSONB`,
`NUMERIC`, `DATE`, enum and array columns. Call `db.clear_schema_cache()`
after changing tables at runtime. Raw SQL is not cast; write casts yourself
(`?::jsonb`).

## Query builder

```rust
let users: Vec<User> = db.table("users")
    .select(&["id", "name", "email"])
    .where_("active", true)
    .where_op("age", ">=", 18)
    .where_group(|q| q.where_("role", "admin").or_where("role", "editor"))   // ( ... OR ... )
    .where_in("team_id", [1, 2, 3])
    .where_between("score", 50, 100)
    .where_null("deleted_at")
    .where_like("email", "%@example.com")
    .where_column("updated_at", ">", "created_at")
    .where_raw("score > ? OR vip = ?", [Value::Int(90), Value::Bool(true)])
    .when(only_recent, |q| q.where_op("created_at", ">", since))
    .join("teams", "teams.id", "=", "users.team_id")
    .order_by_desc("created_at")
    .limit(20)
    .offset(40)
    .get()
    .await?;
```

In raw SQL (`where_raw`, `select_raw`, `order_by_raw_bind`...) each `?` is a
bound value. A `?` inside a quoted string (`'why?'`) stays as it is, and
`??` writes a literal `?`, e.g. Postgres' JSONB operator: `"tags ?? ?"`.

When visitors choose the sort order (`?sort=-created_at`), use `sort`, which
only accepts the columns you list; a leading `-` means descending:

```rust
let posts = Post::query().sort(&params.sort, &["title", "created_at"]).get().await?;
```

Never pass visitor input to `order_by`: sorting by any column lets someone
work out values they cannot see (such as password hashes) from the order of
the results.

### Subqueries, grouping and unions

```rust
// WHERE EXISTS / IN (subquery)
let has_orders = db.table("orders").select_raw("1", []).where_column("orders.user_id", "=", "users.id");
let buyers = db.table("users").where_exists(has_orders);
let vips = db.table("users").where_in_query("id", db.table("vip_list").select(&["user_id"]));

// Computed columns
let users = db.table("users")
    .select_sub(db.table("orders").select_raw("COUNT(*)", []).where_column("orders.user_id", "=", "users.id"), "orders_count");

// GROUP BY / HAVING
let busy: Vec<(i64, i64)> = db.table("orders")
    .select_raw("user_id, COUNT(*) AS n", [])
    .group_by("user_id")
    .having("COUNT(*)", ">", 5)
    .get().await?;

// UNION
let ids = db.table("customers").select(&["email"]).union(db.table("leads").select(&["email"]));
```

`count()` stays correct with `GROUP BY`, `DISTINCT` and unions: it counts the
rows of the whole query.

### Methods

| method | returns |
|--------|---------|
| `get::<T>()`, `get_json()` | `Vec<T>` / JSON objects |
| `first::<T>()`, `first_or_fail::<T>()` | `Option<T>` / `T` or 404 |
| `find::<T>(id)`, `find_by::<T>(col, v)` | `T` or 404 |
| `count()`, `exists()`, `doesnt_exist()`, `sum`, `avg`, `max`, `min` | aggregates |
| `pluck::<T>(col)` | `Vec<T>` |
| `paginate::<T>(page, per_page)` | `Page<T> { data, total, per_page, current_page, last_page }` |
| `chunk(size, \|rows\| async { .. })` | processes all rows in batches |
| `insert(&data)`, `insert_many(&[rows])` | affected rows (one multi-row statement) |
| `insert_get_id(&data)` | new id (`RETURNING` on Postgres/SQLite, `LAST_INSERT_ID` on MySQL) |
| `insert_or_ignore(&[rows])` | skips rows that hit a unique constraint |
| `upsert(&[rows], &["unique_col"], &["cols_to_update"])` | insert or update on conflict |
| `update(&data)`, `delete()` | affected rows |
| `increment(col, n)`, `decrement(col, n)` | affected rows |
| `lock_for_update()`, `shared_lock()` | `FOR UPDATE` / `FOR SHARE` (use in a transaction; ignored on SQLite) |
| `to_select_sql()` | the generated SQL and bindings |

`data` is any `Serialize` value: a struct or `json!({...})`. Rows map into
any `Deserialize` type. Mapping is lenient: integers become `bool`, numeric
text becomes numbers, and JSON text becomes nested structs or `Vec`s.

Identifiers are quoted for each dialect and values are always bound, never
interpolated. Unknown operators are rejected.

### Raw SQL

```rust
let rows: Vec<(i64, String)> = db.select("SELECT id, name FROM users WHERE id > ?", [10]).await?;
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

## Models

```rust
#[derive(Debug, Clone, Serialize, Deserialize, Model)]
#[model(timestamps, soft_deletes, fillable = "name, email")]   // table defaults to "users"
pub struct User {
    pub id: i64,                              // primary key `id` (or #[model(primary_key)])
    pub name: String,
    pub email: String,
    #[serde(skip_serializing, default)]
    pub password_hash: String,
    pub settings: Option<serde_json::Value>,  // JSON / JSONB column
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub deleted_at: Option<String>,
}
```

```rust
let u = User::create(&json!({"name": "Ann", "email": "ann@x.io"})).await?;  // sets timestamps
let u = User::find(1).await?;                        // 404: "User 1 not found"
let all = User::all().await?;
let many = User::query().find_many([1, 2, 3]).await?;
let admins = User::query().where_("role", "admin").latest().paginate(1, 20).await?;
let mut u = u;
u.fill(&input)?;                                     // respects fillable / guarded
u.save().await?;
u.delete().await?;                                   // soft delete
u.restore().await?;
u.force_delete().await?;
let fresh = u.refresh().await?;
```

### Where the database comes from

Model calls don't take a `&db`. They use the **current database**, found in
this order:

1. inside `db.scope(async { ... })`, or a `db.transaction(...)` closure: that database (or transaction);
2. in a request: the `Db` registered with `App::new().state(db)`. Each app uses its own,
   so tests with separate databases stay isolated. With database-per-tenant
   (`TenantDatabases`), it is the tenant's database;
3. otherwise, the global default: the first `Db::connect_env()` connection, or
   one set with `Db::set_global(db)`. This covers `tokio::spawn`ed tasks and jobs.

Without any of these, the call fails with an error that explains the fix.

To use a specific database, put `on(&db)` in front, or add `_on` to the
instance methods:

```rust
let u = User::on(&db).find(1).await?;                // also on(&tx) in a transaction
let u = User::on(&db).create(&input).await?;
u.save_on(&db).await?;                               // delete_on, force_delete_on, restore_on, refresh_on
```

In tests, either call `on(&db)` or run the code in `db.scope(...)`:

```rust
let db = test_db().await;
db.scope(async {
    let post = Post::create(&json!({"title": "Hi"})).await.unwrap();
    assert_eq!(Post::all().await.unwrap().len(), 1);
}).await;
```

A query picks its database **when it is built**, so build it inside the
scope: `db.scope(async { Post::query().count().await })`, not
`db.scope(Post::query().count())`.

Inside a transaction, the short form joins the transaction automatically:

```rust
db.transaction(|_tx| async {
    let order = Order::create(&input).await?;        // in the transaction
    Payment::create(&json!({"order_id": order.id, "amount": order.total})).await?;
    Ok(())
}).await?;
```

Model options: `#[model(table = "...", primary_key = "...", timestamps,
soft_deletes, fillable = "a, b", guarded = "role, is_admin", searchable = "title, body",
morph_name = "...", hooks)]`.

- **Mass assignment:** `create` and `fill` keep only `fillable` columns
  (when set) and always drop `guarded` ones. `force_create` bypasses both,
  for trusted data.
- **Soft deletes:** `delete()` sets `deleted_at`. Queries and eager loads
  hide deleted rows unless you call `with_trashed()` or `only_trashed()`.

### Relations

Declare relations on fields. Every relation field needs `#[serde(default)]`,
so models still load when the relation isn't requested.

```rust
#[derive(Debug, Clone, Serialize, Deserialize, Model)]
pub struct User {
    pub id: i64,
    pub name: String,
    #[model(has_many)] #[serde(default)]                  // posts.user_id = users.id
    pub posts: Vec<Post>,
    #[model(has_one)] #[serde(default)]                   // profiles.user_id
    pub profile: Option<Profile>,
    #[model(belongs_to_many)] #[serde(default)]           // pivot role_user(user_id, role_id)
    pub roles: Vec<Role>,
    #[model(skip)] #[serde(default)]
    pub posts_count: Option<i64>,                         // filled by with_count
}

#[derive(Debug, Clone, Serialize, Deserialize, Model)]
pub struct Post {
    pub id: i64,
    pub user_id: i64,
    pub title: String,
    #[model(belongs_to(foreign_key = "user_id"))] #[serde(default)]
    pub author: Option<User>,
    #[model(morph_many(name = "commentable"))] #[serde(default)]   // comments.commentable_type / _id
    pub comments: Vec<Comment>,
}
```

| attribute | defaults | options |
|-----------|----------|---------|
| `has_many`, `has_one` | `foreign_key = "<model>_id"`, `local_key` = primary key | `foreign_key`, `local_key` |
| `belongs_to` | `foreign_key = "<field>_id"`, `owner_key` = related primary key | `foreign_key`, `owner_key` |
| `belongs_to_many` | `pivot` = both names, alphabetical (`role_user`), `<model>_id` keys | `pivot`, `foreign_pivot_key`, `related_pivot_key`, `local_key` |
| `morph_many`, `morph_one` | — | `name` (required), `local_key` |

```rust
// Eager loading, nested, one query per relation (no N+1):
let users = User::query().with(&["posts.comments", "posts.author", "profile", "roles"]).get().await?;

// Counts and existence:
let users = User::query().with_count(&["posts"]).get().await?;                    // users[0].posts_count
let authors = User::query().where_has("posts", |q| q.where_("published", true)).get().await?;
let lurkers = User::query().doesnt_have("posts").get().await?;
let with_roles = User::query().has("roles").count().await?;

// Polymorphic, from either side:
let comments = post.morph_many::<Comment>("commentable").get().await?;
let parent: Option<Post> = comment.morph_to::<Post>(&comment.commentable_type, comment.commentable_id).await?;

// Ad-hoc relation queries still work:
let posts = user.has_many::<Post>("user_id").order_by("id").get().await?;
let roles = user.belongs_to_many::<Role>("role_user", "user_id", "role_id").get().await?;
```

Polymorphic `*_type` columns store the model's `MORPH_NAME`, which is its
table name unless you set `morph_name`.

### Scopes

```rust
fn published(q: ModelQuery<Post>) -> ModelQuery<Post> { q.where_("published", true) }
fn by(user: i64) -> impl FnOnce(ModelQuery<Post>) -> ModelQuery<Post> { move |q| q.where_("user_id", user) }

let posts = Post::query().scope(published).scope(by(7)).latest().get().await?;
```

A **global scope** applies to every query of a model. Skip it with
`without_global_scope()`.

### Hooks

Add `#[model(hooks)]` and implement `ModelHooks`:

```rust
#[derive(Debug, Clone, Serialize, Deserialize, Model)]
#[model(timestamps, hooks)]
pub struct Post { pub id: i64, pub title: String, pub slug: String, pub published: bool }

impl ModelHooks for Post {
    fn global_scope(q: QueryBuilder) -> QueryBuilder { q.where_("published", true) }

    async fn creating(data: &mut serde_json::Value, _db: &Db) -> Result<()> {
        let title = data["title"].as_str().unwrap_or_default().to_string();
        data["slug"] = slugify(&title).into();
        Ok(())
    }
    async fn created(&self, db: &Db) -> Result<()> { /* e.g. dispatch a job */ Ok(()) }
}
```

Available hooks: `creating(&mut data)`, `created`, `updating(&mut data)`,
`updated`, `deleting` and `deleted`. Returning `Err` from a `*ing` hook
cancels the operation. Hooks run for `create`, `save` and `delete` on a
model, not for bulk `query().update()` / `query().delete()`.

### Full-text search

Mark the columns to search, create the index once in a migration, then call
`search`. It uses each database's own search engine, not `LIKE`:

```rust
#[derive(Debug, Clone, Serialize, Deserialize, Model)]
#[model(searchable = "title, body")]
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

### Chunking

```rust
User::query().where_("active", true).chunk(500, |users| async move {
    for u in users { /* ... */ }
    Ok(())
}).await?;
```

Model chunks page by primary key (`WHERE id > last ORDER BY id`), so they
stay fast on large tables and don't skip rows when you update as you go.

## Query log

In development, browser requests record every SQL statement they run. When
such a request fails, the error page lists the queries and their timings.
Statements are also logged at `debug` level under the `chyabrung::sql`
target (`RUST_LOG=chyabrung::sql=debug`).

## Testing against real databases

The ORM and search test suites (`crates/framework/tests/orm.rs`, `search.rs`) always run on SQLite.
They also run on real servers when these variables are set:

```sh
CHY_TEST_POSTGRES_URL=postgres://user:pass@localhost/chyabrung_test cargo test -p chyabrung --features full --test orm --test search
CHY_TEST_MYSQL_URL=mysql://user:pass@localhost/chyabrung_test       cargo test -p chyabrung --features full --test orm --test search
```

Use a dedicated database: the tests drop and recreate their tables. CI runs
them against PostgreSQL and MySQL service containers (`.github/workflows/ci.yml`).
