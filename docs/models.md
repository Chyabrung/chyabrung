# Models

A model is a table in Rust. Each row becomes a value of your struct, so you work with
`post.title` instead of SQL. Put `#[model]` on a struct; each field is a column:

```rust
use chyabrung::prelude::*;

#[model]
pub struct User {
    pub id: i64,
    pub name: String,
    pub email: String,
    pub settings: Option<serde_json::Value>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    pub deleted_at: Option<Timestamp>,
}
```

`chy make:model User -m` writes a model and its [migration](migrations.md).

That is all a model needs. `#[model]` works the rest out from the struct:

- the table is the plural of the struct name: `User` → `users`, `Category` → `categories`;
- the primary key is `id`;
- `created_at` and `updated_at` fields are filled in when a row is created or changed;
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

## Reading and saving

```rust
let u = User::create(&json!({"name": "Ann", "email": "ann@x.io"})).await?;  // sets timestamps
let u = User::find(1).await?;                        // 404: "User 1 not found"
let all = User::all().await?;
let many = User::query().find_many([1, 2, 3]).await?;
let admins = User::query().where_("role", "admin").latest().paginate(1, 20).await?;

let mut u = u;
u.edit(|u| u.fill(&input)).await?;                   // changes and saves the fields of `input`
u.edit(|u| {                                         // or one by one
    u.name = "Ann B.".into();
    Ok(())
})
.await?;
let u = u.refresh().await?;                          // read it again

u.delete().await?;                                   // soft delete, with a `deleted_at` field
u.restore().await?;
u.force_delete().await?;                             // gone for good
```

### `edit` or `save`

`edit` writes only the columns you changed. `save` writes every column, with the values this
model has now:

```rust
u.name = "Ann B.".into();
u.save().await?;
```

If another request changed the email of this user after you loaded `u`, `save` puts the old email
back and `edit` leaves the new one. So use `edit` for a row that others can change too.
`edit` sends nothing when nothing changed, or when the function returns an error.
Neither one is right for counting: when two requests add 1 at the same moment, both may write the
same number. Use [`increment`](query-builder.md#changing-rows), which lets the database count.

`save` never changes `deleted_at`. That is what `delete` and `restore` are for.

A query on a model has the methods of the [query builder](query-builder.md#queries-on-models). To load
posts together with their author, see [Relationships](relationships.md).

## Options

Options go in `#[model(...)]`, all optional:

| option | example | meaning |
|--------|---------|---------|
| `table` | `table = "people"` | another table name |
| `primary_key` | `primary_key = "uuid"` | another key column (or `#[primary_key]` on the field) |
| `fillable` | `fillable = ["name", "email"]` | the only columns `create`/`fill` take from input |
| `guarded` | `guarded = ["role"]` | columns `create`/`fill` never take from input |
| `searchable` | `searchable = ["title", "body"]` | columns for [full-text search](database.md#full-text-search) |
| `morph_name` | `morph_name = "post"` | the value stored in polymorphic `*_type` columns |
| `hooks` | `hooks` | you implement `ModelHooks` (see [Hooks](#hooks)) |
| `graphql` | `graphql` | also a type in your [GraphQL API](graphql.md#models) |
| `no_schema` | `no_schema` | leave the model out of the OpenAPI schemas |

A field that is not a column of the table gets `#[not_column]`.

## Mass assignment

`create` and `fill` keep only `fillable` columns
(when set) and always drop `guarded` ones. They never take `created_at`,
`updated_at` or `deleted_at` from the data, and no `id` when the database counts it up.
`force_create` bypasses all of this, for trusted data. Guard columns a visitor must not choose:
`#[model(guarded = ["role"])]`. `chy doctor` warns about models where a
column like `role` or `is_admin` is open.

## Soft deletes

With a `deleted_at` field, `delete()` sets `deleted_at`. Queries and eager loads
hide deleted rows unless you call `with_trashed()` or `only_trashed()`.

## Scopes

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

A **global scope** applies to every query of a model, and to the rows other models load,
count or look for through a [relation](relationships.md). Skip it with
`without_global_scope()`, on a relation too: `user.posts().without_global_scope()`.

## Unique slugs

`unique_slug` turns a title into a slug no other row has:

```rust
let slug = Post::unique_slug("Hello World").await?;   // "hello-world", then "hello-world-2", ...
Post::create(&json!({ "slug": slug, "title": "Hello World" })).await?;
```

It looks in the `slug` column and counts soft-deleted rows too. A query limits
where it looks: `Post::query().where_("blog_id", 1).unique_slug(title)`. Keep the
column `.unique()` in the migration: when two people save the same title at
the same moment, the second one gets a `409` instead of a double slug.

## Hooks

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
cancels the operation. When `created` returns `Err`, the new row is removed again.
Hooks run for `create`, `edit`, `save` and `delete` on a model, not for bulk
`query().update()` / `query().delete()`. A bulk update does set `updated_at`.

## Chunking

```rust
User::query().where_("active", true).chunk(500, |users| async move {
    for u in users { /* ... */ }
    Ok(())
}).await?;
```

Model chunks page by primary key (`WHERE id > last ORDER BY id`), so they
stay fast on large tables and don't skip rows when you update as you go.
With a `limit` or an `offset`, a chunk stays inside those rows:
`User::query().limit(1000).chunk(100, ..)` reads the first 1000 by primary key.

## Where the database comes from

Model calls don't take a `&db`. They use the **current database**, found in
this order:

1. inside `db.scope(async { ... })`, or a `db.transaction(...)` closure: that database (or transaction);
2. in a request: the `Db` registered with `App::new().state(db)`. Each app uses its own,
   so tests with separate databases stay isolated. With database-per-tenant
   (`TenantDatabases`), it is the tenant's database. With one database for all
   [tenants](tenancy.md), a model with a `tenant_id` only sees the rows of the current one;
3. otherwise, the global default: the first `Db::connect_env()` connection, or
   one set with `Db::set_global(db)`. This covers `tokio::spawn`ed tasks and jobs.

Without any of these, the call fails with an error that explains the fix.

To use a specific database, put `on(&db)` in front, or add `_on` to the
instance methods:

```rust
let u = User::on(&db).find(1).await?;                // also on(&tx) in a transaction
let u = User::on(&db).create(&input).await?;
u.save_on(&db).await?;                               // edit_on, delete_on, force_delete_on, restore_on, refresh_on, load_on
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
