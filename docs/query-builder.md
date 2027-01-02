# Query builder

The query builder writes SQL for you, in Rust. The same code runs on
PostgreSQL, MySQL and SQLite.

```rust
let users: Vec<User> = db.table("users")
    .where_("active", true)
    .order_by("name")
    .limit(20)
    .get()
    .await?;
```

Start with `db.table("...")`, add the parts you need, and end with a method that
runs the query, such as `get`, `first`, `count`, `update` or `delete`.

`User` can be any struct with `#[derive(Deserialize)]`. For a table you use often,
make a [model](models.md). Most methods on this page work on models too:
see [Queries on models](#queries-on-models).

Values are always sent apart from the SQL, so text from a visitor is safe as a value.
Column names, table names and raw SQL are not values: never build those from
visitor input.

## Getting rows

```rust
let users: Vec<User> = db.table("users").get().await?;                  // all rows
let user: User = db.table("users").find(1).await?;                      // by id, 404 if missing
let user: User = db.table("users").find_by("email", "ann@x.io").await?; // by another column, 404 if missing
let user: Option<User> = db.table("users").where_("role", "admin").first().await?;
let user: User = db.table("users").where_("role", "admin").first_or_fail().await?;   // 404 if missing
let emails: Vec<String> = db.table("users").pluck("email").await?;      // one column
let rows = db.table("users").get_json().await?;                         // JSON objects, no struct needed
```

Rows also fit into tuples, in the order of the selected columns:

```rust
let names: Vec<(i64, String)> = db.table("users").select(&["id", "name"]).get().await?;
```

The struct doesn't have to match the database type exactly: integers become
`bool`, numeric text becomes numbers, and JSON text becomes structs or `Vec`s.

### Counting and adding up

```rust
let total = db.table("orders").count().await?;                        // i64
let any = db.table("orders").where_("status", "open").exists().await?;
let none = db.table("orders").where_("status", "open").doesnt_exist().await?;

let cents: i64 = db.table("orders").sum("cents").await?;              // 0 without rows
let total: String = db.table("orders").sum("total").await?;           // a DECIMAL column, exact
let average = db.table("orders").avg("total").await?;                 // Option<f64>
let highest: Option<i64> = db.table("orders").max("total").await?;
let lowest: Option<i64> = db.table("orders").min("total").await?;
```

`count()` stays correct with `group_by`, `distinct` and unions: it counts the rows of
the whole query.

### Pages

```rust
let page: Page<User> = db.table("users").order_by("id").paginate(1, 20).await?;   // page 1, 20 per page

page.total;          // rows on all pages together
page.current_page;
page.last_page;
page.has_more();     // is there a next page?
page.data;           // the rows
```

A page holds 1000 rows at most. `page.map(|user| ...)` changes every row and keeps the
page numbers. See [Pagination](pagination.md) for page links in views and JSON APIs.

### Many rows

`chunk` reads a big table piece by piece, so it never sits in memory as a whole:

```rust
db.table("users").order_by("id").chunk(500, |users: Vec<User>| async move {
    for user in users {
        println!("{}", user.name);
    }
    Ok(())
}).await?;
```

Give it an order, so no row is skipped or read twice. If you change the rows as you
go, use [chunk on a model](models.md#chunking), which pages by primary key.

## Choosing columns

```rust
let users: Vec<User> = db.table("users").select(&["id", "name"]).get().await?;

let mut query = db.table("users").select(&["id", "name"]);
if with_email {
    query = query.add_select(&["email"]);       // keeps the columns chosen before
}
let rows = query.get_json().await?;

let roles: Vec<String> = db.table("users").select(&["role"]).distinct().get().await?;   // each role once
```

Rename a column with `as`: `select(&["name as full_name"])`. For anything that is
not a plain column, use `select_raw`:

```rust
let rows = db.table("orders")
    .select(&["id"])
    .select_raw("total * ? AS with_tax", [Value::from(1.13)])
    .get_json()
    .await?;
```

## Conditions

Conditions are joined with `AND`:

```rust
let users: Vec<User> = db.table("users")
    .where_("active", true)                       // active = true
    .where_op("age", ">=", 18)                    // age >= 18
    .where_like("email", "%@example.com")         // email LIKE '%@example.com'
    .get()
    .await?;
```

| method | SQL |
|--------|-----|
| `where_("role", "admin")` | `role = 'admin'` |
| `filter("role", "admin")` | the same as `where_` |
| `where_op("age", ">", 18)` | `age > 18` |
| `where_like("name", "Ann%")` | `name LIKE 'Ann%'` |
| `where_in("id", [1, 2, 3])` | `id IN (1, 2, 3)` |
| `where_not_in("id", [1, 2, 3])` | `id NOT IN (1, 2, 3)` |
| `where_between("age", 18, 30)` | `age BETWEEN 18 AND 30` |
| `where_not_between("age", 18, 30)` | `age NOT BETWEEN 18 AND 30` |
| `where_null("deleted_at")` | `deleted_at IS NULL` |
| `where_not_null("deleted_at")` | `deleted_at IS NOT NULL` |
| `where_column("updated_at", ">", "created_at")` | `updated_at > created_at` |
| `where_raw("age > ? OR vip = ?", [18.into(), true.into()])` | the SQL you write |

`where_op` and the other methods with an operator accept `=`, `!=`, `<`, `>`, `<=`,
`>=`, `LIKE`, `NOT LIKE` and `ILIKE` (only PostgreSQL knows `ILIKE`). With any other
operator the query returns an error.

An empty list is fine: `where_in` then finds nothing, and `where_not_in` leaves out nothing.
A `NULL` in the list of `where_not_in` leaves out the rows where the column is `NULL`.

### Or

| method | SQL |
|--------|-----|
| `or_where("role", "admin")` | `OR role = 'admin'` |
| `or_where_op("age", ">", 65)` | `OR age > 65` |
| `or_where_column("updated_at", ">", "created_at")` | `OR updated_at > created_at` |
| `or_where_raw("age > ?", [65.into()])` | `OR (age > 65)` |
| `or_where_group(\|q\| ...)` | `OR ( ... )` |
| `or_where_exists(subquery)` | `OR EXISTS ( ... )` |

When you mix `AND` and `OR`, put the `OR` part in a group:

```rust
// active = true AND (role = 'admin' OR role = 'editor')
let staff: Vec<User> = db.table("users")
    .where_("active", true)
    .where_group(|q| q.where_("role", "admin").or_where("role", "editor"))
    .get()
    .await?;

// role = 'admin' OR (age > 65 AND active = true)
let users: Vec<User> = db.table("users")
    .where_("role", "admin")
    .or_where_group(|q| q.where_op("age", ">", 65).where_("active", true))
    .get()
    .await?;
```

A group also gives you an `OR` for methods that have no `or_` form:
`or_where_group(|q| q.where_in("id", [1, 2]))`.

### Conditions that always hold

A later `or_where` can let in rows that an earlier `where_` keeps out. For rules about
who may see a row, use `where_always`:

```rust
// (title = 'News' OR title = 'Events') AND (user_id = 7)
let posts = db.table("posts")
    .where_always(|q| q.where_("user_id", 7))
    .where_("title", "News")
    .or_where("title", "Events")
    .get_json()
    .await?;
```

`scoped_to("team_id", 7)` goes further: reads, updates and deletes only see the rows of
that team, and inserted rows get its `team_id`. No update can change the `team_id` of a row: in
`update` it is ignored, and `increment` returns an error.

### Optional filters

`when` adds a part only if the condition is true:

```rust
let users: Vec<User> = db.table("users")
    .when(only_active, |q| q.where_("active", true))
    .when(!search.is_empty(), |q| q.where_like("name", format!("%{search}%")))
    .get()
    .await?;
```

## Order and limit

| method | what it does |
|--------|--------------|
| `order_by("name")` | A to Z, lowest first |
| `order_by_desc("age")` | Z to A, highest first |
| `latest()` | newest first, by `created_at` |
| `oldest()` | oldest first, by `created_at` |
| `order_by_raw("LENGTH(name)")` | by any SQL expression |
| `order_by_raw_bind("role = ? DESC", ["admin".into()])` | the same, with values |
| `reorder()` | removes every order set before |
| `limit(10)` or `take(10)` | at most 10 rows |
| `offset(20)` or `skip(20)` | leaves out the first 20 rows |

Call `order_by` more than once to sort rows that are equal by the next column.

When visitors choose the order (`?sort=-created_at`), use `sort`. It only accepts the
columns you list, and a leading `-` means highest first:

```rust
let users: Vec<User> = db.table("users").sort(&sort, &["name", "created_at"]).get().await?;
```

Never pass visitor input to `order_by`: sorting by any column lets someone work out
values they cannot see (such as password hashes) from the order of the results.

## Joins

```rust
// users that have a team
let rows = db.table("users")
    .join("teams", "teams.id", "=", "users.team_id")
    .select(&["users.name", "teams.name as team"])
    .get_json()
    .await?;

// all users; `team` is null for those without one
let rows = db.table("users")
    .left_join("teams", "teams.id", "=", "users.team_id")
    .select(&["users.name", "teams.name as team"])
    .get_json()
    .await?;
```

`right_join` keeps every row of the joined table instead. Older SQLite versions don't
have it.

When two tables have a column with the same name, such as `id`, write the table before it and give
one of them another name: `.select(&["users.id", "teams.id as team_id"])`.

On a model, a join finds and sorts rows, and you get the model with its own columns:

```rust
let users = User::query()
    .join("teams", "teams.id", "=", "users.team_id")
    .where_("teams.city", "Pokhara")
    .latest()
    .get()
    .await?;
```

When both tables have a column with the same name, write the table in front:
`where_("users.name", "Ann")`.

## Groups

```rust
// users with more than 5 orders
let busy: Vec<(i64, i64)> = db.table("orders")
    .select_raw("user_id, COUNT(*) AS orders", [])
    .group_by("user_id")
    .having("COUNT(*)", ">", 5)
    .get()
    .await?;

// the same with a condition written in SQL
let big: Vec<(i64, i64)> = db.table("orders")
    .select_raw("user_id, COUNT(*) AS orders", [])
    .group_by("user_id")
    .having_raw("COUNT(*) > ? OR SUM(total) > ?", [5.into(), 1000.into()])
    .get()
    .await?;
```

## Subqueries

A query can be part of another query:

```rust
let orders = db.table("orders").select_raw("1", []).where_column("orders.user_id", "=", "users.id");

let buyers: Vec<User> = db.table("users").where_exists(orders.clone()).get().await?;       // with an order
let others: Vec<User> = db.table("users").where_not_exists(orders.clone()).get().await?;   // without one
let users: Vec<User> = db.table("users").where_("role", "admin").or_where_exists(orders).get().await?;
```

```rust
let open = db.table("orders").where_("status", "open").select(&["user_id"]);

let waiting: Vec<User> = db.table("users").where_in_query("id", open.clone()).get().await?;
let done: Vec<User> = db.table("users").where_not_in_query("id", open).get().await?;
```

If the subquery of `where_not_in_query` can return `NULL`, SQL finds no rows at all.
Add `where_not_null` to the subquery, or use `where_not_exists`.

`select_sub` adds the result of a subquery as a column:

```rust
let orders = db.table("orders").select_raw("COUNT(*)", []).where_column("orders.user_id", "=", "users.id");
let rows = db.table("users").select_sub(orders, "orders_count").get_json().await?;
```

## Unions

Put the rows of two queries together:

```rust
let customers = db.table("customers").select(&["email"]);
let leads = db.table("leads").select(&["email"]);

let emails: Vec<String> = customers.clone().union(leads.clone()).get().await?;   // each email once
let all: Vec<String> = customers.union_all(leads).get().await?;                  // with doubles
```

Set `order_by` and `limit` on the first query. They apply to the whole result.

## Adding rows

The data is a struct with `#[derive(Serialize)]` or `json!({...})`:

```rust
db.table("users").insert(&json!({ "name": "Ann", "email": "ann@example.com" })).await?;

let id = db.table("users").insert_get_id(&json!({ "name": "Bo", "email": "bo@example.com" })).await?;

db.table("users").insert_many(&[
    json!({ "name": "Cy", "email": "cy@example.com" }),
    json!({ "name": "Di", "email": "di@example.com" }),
]).await?;
```

`insert_many` inserts all rows or none. A column that a row leaves out gets its default from
the migration.

When a row may exist already:

```rust
let rows = [json!({ "sku": "CHY-1", "price": 99 })];

db.table("products").insert_or_ignore(&rows).await?;                  // skip rows that exist
db.table("products").upsert(&rows, &["sku"], &["price"]).await?;      // or update their price
```

`upsert` takes the rows, the columns that tell if a row exists, and the columns to
update. With an empty last list it updates every column you gave. Both methods
need a unique index on the column (`sku` here).

## Changing rows

```rust
let changed = db.table("users").where_("id", 1).update(&json!({ "name": "Ann B." })).await?;

db.table("products").where_("sku", "CHY-1").increment("stock", 5).await?;
db.table("products").where_("sku", "CHY-1").decrement("stock", 1).await?;
```

## Deleting rows

```rust
let deleted = db.table("orders").where_("status", "cancelled").delete().await?;
```

`update`, `increment`, `decrement` and `delete` return how many rows they changed.
**Without a condition they change every row of the table.**

They follow `order_by` and `limit` too, e.g. to delete the 100 oldest rows. Joins and
`offset` also work, but not on MySQL.

## Locking rows

Inside a [transaction](database.md#transactions-and-locking), a lock stops others from
changing the rows you read until you are done:

```rust
db.transaction(|tx| async move {
    let stock: i64 = tx.table("products").where_("sku", "CHY-1").select(&["stock"])
        .lock_for_update()
        .first_or_fail()
        .await?;
    if stock > 0 {
        tx.table("products").where_("sku", "CHY-1").decrement("stock", 1).await?;
    }
    Ok(())
}).await?;
```

| method | what others can do |
|--------|--------------------|
| `lock_for_update()` | wait until you are done before they lock or change the rows |
| `lock_for_update_skip_locked()` | the same, and your query leaves out rows that others have locked. Good for several workers on one list of tasks |
| `shared_lock()` | read and share the rows, but not change them |

SQLite has no row locks and ignores all three.
`lock_for_update_skip_locked` needs MySQL 8 or MariaDB 10.6.

## Search

```rust
let posts = db.table("posts").search(&["title", "body"], "drum").limit(10).get_json().await?;
```

This needs a search index. See [Full-text search](database.md#full-text-search).

## Queries on models

A model starts with `Post::query()` and gives you `Post`s:

```rust
let posts = Post::query()
    .where_("published", true)
    .where_not_null("title")
    .where_not_in("id", [4, 5])
    .oldest()
    .get()
    .await?;
```

Models also filter by [relations](relationships.md), with `where_has` and
`doesnt_have`, and hide soft-deleted rows.

A few methods are only on `db.table(...)`, such as `add_select`, `right_join`, `union`,
`sum` and `pluck`. Call `builder()` to go on with them. The conditions stay, and so does
the hiding of deleted rows:

```rust
let titles: Vec<String> = Post::query().where_("published", true).builder().pluck("title").await?;
```

## Raw SQL in a query

In `where_raw`, `select_raw`, `having_raw` and `order_by_raw_bind`, every `?` stands for a
value from the list after it. Never put a visitor's text into the SQL itself:

```rust
let users: Vec<User> = db.table("users")
    .where_raw("LOWER(name) = ?", [name.to_lowercase().into()])
    .get()
    .await?;
```

A `?` inside quotes (`'why?'`) stays as it is, and `??` writes a real `?`, e.g. for
PostgreSQL's JSONB operator: `"tags ?? ?"`.

To write the whole statement yourself, see [Raw SQL](database.md#raw-sql).

## Seeing the SQL

```rust
let sql = db.table("users").where_("active", true).to_select_sql();
println!("{} {:?}", sql.text, sql.binds);
```

In development, the terminal and the error page show the queries of a request. See
[Query log](database.md#query-log).
