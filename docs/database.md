# Database

Chyabrung's database layer runs on SQLx's `Any` driver, so the same code
works on **PostgreSQL**, **MySQL** and **SQLite**. Enable drivers with the
`sqlite`, `postgres` and `mysql` features.

## Connecting

```rust
let db = Db::connect_env().await;                  // DATABASE_URL; never panics (queries return 503 if down)
let db = Db::try_connect_env().await?;             // same, but returns the error
let db = Db::connect("postgres://user:pass@localhost/app").await?;
let db = Db::connect_with(url, DbOptions { max_connections: 20, ..Default::default() }).await?;
let db = Db::memory().await?;                      // in-memory SQLite

App::new().state(db)                               // then State<Db> in handlers
```

`Db` is a cloneable handle to a connection pool. `sqlite://app.db` creates
the file if needed.

## Query builder

```rust
let users: Vec<User> = db.table("users")
    .select(&["id", "name", "email"])
    .where_("active", true)
    .where_op("age", ">=", 18)
    .or_where("role", "admin")
    .where_in("team_id", [1, 2, 3])
    .where_null("deleted_at")
    .where_like("email", "%@example.com")
    .where_raw("score > ? OR vip = ?", [Value::Int(90), Value::Bool(true)])
    .join("teams", "teams.id", "=", "users.team_id")
    .order_by_desc("created_at")
    .limit(20)
    .offset(40)
    .get()
    .await?;
```

| method | returns |
|--------|---------|
| `get::<T>()` | `Vec<T>` |
| `first::<T>()` | `Option<T>` |
| `first_or_fail::<T>()` | `T` or 404 |
| `find::<T>(id)` | `T` by `id`, or 404 |
| `count()`, `exists()`, `sum(col)`, `max(col)`, `min(col)` | aggregates |
| `pluck::<T>(col)` | `Vec<T>` |
| `paginate::<T>(page, per_page)` | `Page<T> { data, total, per_page, current_page, last_page }` |
| `insert(&data)` | affected rows |
| `insert_get_id(&data)` | new id (`RETURNING` on Postgres/SQLite, `LAST_INSERT_ID` on MySQL) |
| `update(&data)`, `delete()` | affected rows |
| `increment(col, n)`, `decrement(col, n)` | affected rows |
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

## Transactions

```rust
db.transaction(|tx| async move {
    tx.table("accounts").where_("id", from).decrement("balance", amount).await?;
    tx.table("accounts").where_("id", to).increment("balance", amount).await?;
    Ok(())
}).await?;      // commits on Ok, rolls back on Err

let tx = db.begin().await?;   // manual: tx.commit().await? / tx.rollback().await?
```

## Models

```rust
#[derive(Debug, Clone, Serialize, Deserialize, Model)]
#[model(table = "users", timestamps)]        // table defaults to snake_case plural: "users"
pub struct User {
    pub id: i64,                              // primary key `id` (or #[model(primary_key)])
    pub name: String,
    #[serde(skip_serializing, default)]
    pub password_hash: String,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    #[model(skip)] #[serde(default)]
    pub post_count: Option<i64>,              // not persisted
}
```

```rust
let u = User::create(&db, &json!({"name": "Ann", "password_hash": h})).await?;  // sets timestamps
let u = User::find(&db, 1).await?;                    // 404: "User 1 not found"
let all = User::all(&db).await?;
let admins = User::query(&db).where_("role", "admin").latest().paginate(1, 20).await?;
let mut u = u; u.name = "Annie".into(); u.save(&db).await?;
u.delete(&db).await?;
let fresh = u.refresh(&db).await?;
```

Options: `#[model(table = "...", primary_key = "...", timestamps, soft_deletes)]`.
With `soft_deletes`, `delete()` sets `deleted_at`. Queries then hide deleted
rows unless you call `with_trashed()` or `only_trashed()`.

### Relationships

```rust
// one-to-many
let posts: Vec<Post> = user.has_many::<Post>(&db, "user_id").order_by("id").get().await?;
// one-to-one
let profile: Option<Profile> = user.has_one::<Profile>(&db, "user_id").await?;
// inverse
let author: Option<User> = post.belongs_to::<User>(&db, post.user_id).await?;
// many-to-many through a pivot table
let roles: Vec<Role> = user.belongs_to_many::<Role>(&db, "role_user", "user_id", "role_id").get().await?;
// eager loading (one query for all parents, avoids N+1)
let by_user = User::load_many::<Post>(&db, &users, "user_id").await?;   // HashMap<id, Vec<Post>>
```

## Notes on portability

The `Any` driver supports integers, floats, text, booleans and bytes. For
portable schemas, the [schema builder](migrations.md) stores timestamps,
dates, UUIDs and JSON as text, and SQLite booleans as integers.
PostgreSQL-specific types such as `TIMESTAMPTZ` or `JSONB` can't be decoded
through `Any`. Cast them in SQL (`created_at::text`) or use SQLx directly
via `db.pool()`.
