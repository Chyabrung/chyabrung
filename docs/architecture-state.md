# State and services

A handler needs things that live longer than one request: the database, the mailer, your own
services. They are the *state* of the app. You add them once, and get them anywhere.

## Adding

```rust
App::new()
    .state(db)
    .state(mailer)
    .state(PaymentService::new())
```

The type is the name. There is one value of each type, and adding a second one replaces the
first. Do you need two databases? Give the second a type of its own:

```rust
#[derive(Clone)]
pub struct Reports(pub Db);
```

## Getting

Ask for it in the arguments:

```rust
async fn pay(State(payment): State<PaymentService>, db: Db) -> Result<NoContent> {
    payment.handle().await?;
    Ok(NoContent)
}
```

`Db`, `Mailer`, `Queue` and `Jwt` work without `State(..)`. If the value was never added, the
answer is a `500` that names what is missing.

The handler gets a clone. That is cheap for `Db` and the others, because every clone uses the
same connections. Make your own services cheap to clone too: put large data in an `Arc`. To
change a value that requests share, see
[Sharing a value between requests](concurrency.md#sharing-a-value-between-requests).

## Models without a database argument

You write `Post::find(5).await?`, not `Post::find(&db, 5)`. How does the model know the
database? While a request runs, Chyabrung remembers which app it belongs to. A model looks in
this order:

1. the transaction or `db.scope(..)` the code runs in;
2. the `Db` in the state of the app;
3. the first database that `Db::connect_env()` opened.

So inside a [transaction](database.md#transactions-and-locking) every model uses it, without
you passing it along. To choose one yourself, use `Post::on(&db)`.

The cache, the language of the visitor and the clock of a test are found in the same way.

## Tasks of their own

`tokio::spawn` starts a task that does not know the request anymore, so a model in it may not
find your database. `task::spawn` takes everything along:

```rust
task::spawn(async move {
    let _ = count_view(id).await;
});
```

[Jobs](jobs.md) run outside of requests. They have their own state, which you give the worker
with `.state(..)`.

## What lives how long?

| Lives | Keep it in | For example |
|---|---|---|
| for one request | a variable, or `Extension` from a middleware | the logged-in user |
| as long as the app runs | `.state(..)` | connections, services |
| for a visitor | the [session](auth.md#sessions) | a shopping cart |
| for some time | the [cache](cache.md) | a report that takes long to make |
| forever | the [database](database.md) or [storage](storage.md) | orders, photos |

What is in the memory of the app is gone after a restart, and every server has its own. With
several servers, keep the cache in Redis or the database.
