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
| `update(&data)`, `delete()` | affected rows; `order_by` and `limit` count too |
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

A model is a struct with `#[model]` on top. Each field is a column:

```rust
use chyabrung::prelude::*;

#[model]
pub struct User {
    pub id: i64,
    pub name: String,
    pub email: String,
    #[serde(skip_serializing, default)]
    pub password_hash: String,
    pub settings: Option<serde_json::Value>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    pub deleted_at: Option<Timestamp>,
}
```

That is all a model needs. `#[model]` works the rest out from the struct:

- the table is the plural of the struct name: `User` → `users`, `Category` → `categories`;
- the primary key is `id`;
- `created_at` and `updated_at` fields are filled in on create and save;
- a `deleted_at` field turns on soft deletes;
- `Debug`, `Clone`, `Serialize` and `Deserialize` are derived for you.

`Timestamp` is a point in time in UTC, and `Date` is a day without a time.
They are sent as `2024-05-01T10:00:00Z` and `2024-05-01`. See
[Dates and times](time.md):

```rust
if let Some(t) = post.created_at {
    t.format("%d %b %Y");              // "01 May 2024"
    t.for_humans();                    // "3 days ago"
    t < now();                         // true
    t.plus(1.month());                 // a month later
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

Options go in `#[model(...)]`, all optional:

| option | example | meaning |
|--------|---------|---------|
| `table` | `table = "people"` | another table name |
| `primary_key` | `primary_key = "uuid"` | another key column (or `#[primary_key]` on the field) |
| `fillable` | `fillable = ["name", "email"]` | the only columns `create`/`fill` take from input |
| `guarded` | `guarded = ["role"]` | columns `create`/`fill` never take from input |
| `searchable` | `searchable = ["title", "body"]` | columns for [full-text search](#full-text-search) |
| `morph_name` | `morph_name = "post"` | the value stored in polymorphic `*_type` columns |
| `hooks` | `hooks` | you implement `ModelHooks` (see [Hooks](#hooks)) |
| `no_schema` | `no_schema` | leave the model out of the OpenAPI schemas |

A field that is not a column of the table gets `#[not_column]`.

- **Mass assignment:** `create` and `fill` keep only `fillable` columns
  (when set) and always drop `guarded` ones. They never take `created_at`,
  `updated_at` or `deleted_at` from the data. `force_create` bypasses all of
  this, for trusted data. Guard columns a visitor must not choose:
  `#[model(guarded = ["role"])]`. `chy doctor` warns about models where a
  column like `role` or `is_admin` is open.
- **Soft deletes:** `delete()` sets `deleted_at`. Queries and eager loads
  hide deleted rows unless you call `with_trashed()` or `only_trashed()`.

### Relations

A relation is a field with the relation's name on top. Use `Vec<...>` for
many and `Option<...>` for one:

```rust
#[model]
pub struct User {
    pub id: i64,
    pub name: String,

    #[has_many]
    pub posts: Vec<Post>,
    #[has_one]
    pub profile: Option<Profile>,
    #[belongs_to_many]
    pub roles: Vec<Role>,
}

#[model]
pub struct Post {
    pub id: i64,
    pub user_id: i64,
    pub title: String,

    #[belongs_to]
    pub author: Option<User>,
    #[morph_many(name = "commentable")]
    pub comments: Vec<Comment>,
}
```

Each relation can be used two ways.

**As a method**, it is a query you can keep building on:

```rust
let posts = user.posts().get().await?;
let drafts = user.posts().where_("published", false).latest().get().await?;
let author = post.author().first().await?;              // Option<User>
let roles = user.roles().count().await?;

let comment = post.comments().create(&json!({ "body": "Nice!" })).await?;   // fills commentable_type / _id
let post = user.posts().create(&input).await?;          // fills user_id
```

**As a field**, it is filled when you ask for it with `with`. Every relation
is loaded with one query, however many rows there are:

```rust
let posts = Post::with(&["author", "comments"]).latest().get().await?;
for post in &posts {
    println!("{} by {:?}", post.title, post.author.as_ref().map(|u| &u.name));
}

let users = User::with(&["posts.comments", "roles"]).get().await?;    // nested: posts and their comments
let user = User::with(&["profile"]).find(1).await?;
```

Fields that were not loaded stay empty (`Vec::new()` or `None`). To load
them on a model you already have, use `load`:

```rust
let mut post = Post::find(1).await?;
post.load(&["author", "comments.author"]).await?;
```

A relation name with a typo fails with a hint: ``"`posts` has no relation
`auther`; did you mean `author`?"``.

Many-to-many relations link and unlink rows in the pivot table:

```rust
user.roles().attach(editor.id).await?;        // add a role_user row (once)
user.roles().detach(editor.id).await?;        // remove it; the role stays
user.roles().sync([1, 2]).await?;             // exactly roles 1 and 2
user.roles().detach_all().await?;
```

The column names follow from the names in the struct:

| relation | the columns it uses | change them with |
|----------|---------------------|------------------|
| `#[has_many]`, `#[has_one]` on `User` | `posts.user_id` → `users.id` | `foreign_key`, `local_key` |
| `#[belongs_to] author: Option<User>` | `posts.author_id`, or else `posts.user_id` → `users.id` | `foreign_key`, `owner_key` |
| `#[belongs_to_many] roles: Vec<Role>` on `User` | pivot table `role_user` with `user_id` and `role_id` | `pivot`, `foreign_pivot_key`, `related_pivot_key`, `local_key` |
| `#[morph_many(name = "commentable")]` | `comments.commentable_id` and `comments.commentable_type` | `name`, `local_key` |

```rust
#[has_many(foreign_key = "writer_id")]
pub posts: Vec<Post>,

#[belongs_to_many(pivot = "memberships")]
pub teams: Vec<Team>,
```

Counting and filtering by relations:

```rust
pub struct User {
    // ...
    #[has_many]
    pub posts: Vec<Post>,
    pub posts_count: Option<i64>,     // filled by with_count, not a column
}

let users = User::query().with_count(&["posts"]).get().await?;       // users[0].posts_count
let authors = User::query().where_has("posts", |q| q.where_("published", true)).get().await?;
let lurkers = User::query().doesnt_have("posts").get().await?;
let with_roles = User::query().has("roles").count().await?;
```

From a polymorphic child back to its parent, put `#[morph_to]` on the
`<name>_type` field:

```rust
#[model]
pub struct Comment {
    pub id: i64,
    #[morph_to]
    pub commentable_type: String,
    pub commentable_id: i64,
    pub body: String,
}

let post: Option<Post> = comment.commentable::<Post>().await?;   // None when it belongs to something else
```

Polymorphic `*_type` columns store the model's `MORPH_NAME`, which is its
table name unless you set `morph_name`.

### Scopes

```rust
fn published(q: ModelQuery<Post>) -> ModelQuery<Post> { q.where_("published", true) }
fn by(user: i64) -> impl FnOnce(ModelQuery<Post>) -> ModelQuery<Post> { move |q| q.where_("user_id", user) }

let posts = Post::query().scope(published).scope(by(7)).latest().get().await?;
```

Use `where_always` for a condition that must hold whatever comes later. A plain
`where_` can be widened by `or_where`; this can't:

```rust
let mine = Post::query().where_always(|q| q.where_("user_id", me));
let posts = mine.where_("pinned", true).or_where("title", "News").get().await?;
// WHERE (user_id = ?) AND (pinned = ? OR title = ?)
```

A **global scope** applies to every query of a model. Skip it with
`without_global_scope()`.

### Unique slugs

`unique_slug` turns a title into a slug no other row has:

```rust
let slug = Post::unique_slug("Hello World").await?;   // "hello-world", then "hello-world-2", ...
Post::create(&json!({ "slug": slug, "title": "Hello World" })).await?;
```

It looks in the `slug` column and counts soft-deleted rows too. A query limits
where it looks: `Post::query().where_("blog_id", 1).unique_slug(title)`. Keep the
column `.unique()` in the migration: when two people save the same title at
the same moment, the second one gets a `409` instead of a double slug.

### Hooks

Add `#[model(hooks)]` and implement `ModelHooks`:

```rust
#[model(hooks)]
pub struct Post { pub id: i64, pub title: String, pub slug: String, pub published: bool }

impl ModelHooks for Post {
    fn global_scope(q: QueryBuilder) -> QueryBuilder { q.where_("published", true) }

    async fn creating(data: &mut serde_json::Value, db: &Db) -> Result<()> {
        let title = data["title"].as_str().unwrap_or_default().to_string();
        data["slug"] = Post::on(db).unique_slug(&title).await?.into();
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

In development, requests record every SQL statement they run. When a page
fails, the error page lists the queries and their timings, and queries that
repeat or are slow are shown in the terminal ([Performance](performance.md)).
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
