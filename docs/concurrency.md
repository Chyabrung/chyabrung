# Concurrency

Your app answers many visitors at the same time, with nothing to set up. While one
request waits for the database, the server works on the others.

Inside one request, your code runs step by step. This page shows how to do several things
at once, how to finish work after the answer is sent, and how to stay safe when two
visitors change the same thing.

| you want to | use |
|-------------|-----|
| wait for a few things at once | [`task::try_join!`](#several-things-at-once) |
| go through a long list, a few at a time | [`buffered`](#a-long-list) |
| answer now and finish the work later | [`task::spawn`](#work-after-the-answer) or a [job](jobs.md) |
| run slow calculations or file work | [`spawn_blocking`](#slow-calculations) |
| let only one do something at a time | [a lock](#one-at-a-time) |

## Several things at once

Each `.await` waits until the step is done. Here the second query starts after the first
one has finished:

```rust
async fn dashboard() -> Result<View> {
    let users = User::all().await?;
    let posts = Post::all().await?;
    Ok(view("dashboard", data! { users, posts }))
}
```

The queries don't need each other, so run them together with `try_join!`. The page now
waits for the slowest one, not for the sum of both:

```rust
use chyabrung::task;

async fn dashboard() -> Result<View> {
    let (users, posts) = task::try_join!(User::all(), Post::all())?;
    Ok(view("dashboard", data! { users, posts }))
}
```

It takes two or more calls, without `.await`, and gives the results in the same order. At
the first error it stops and returns that error.

When you want every result, also if one fails, use `join!`:

```rust
use chyabrung::task;

async fn dashboard() -> Result<View> {
    let (posts, news) = task::join!(Post::all(), load_news());
    let posts = posts?;                             // needed: an error ends the request
    let news = news.unwrap_or_default();            // nice to have: empty when it fails
    Ok(view("dashboard", data! { posts, news }))
}
```

For steps with more than one line, use an `async` block:

```rust
use chyabrung::task;

async fn numbers() -> Result<Json<(i64, i64)>> {
    let numbers = task::try_join!(
        async { User::query().where_("active", true).count().await },
        async { Post::query().count().await },
    )?;
    Ok(Json(numbers))
}
```

- Only do this for steps that don't need each other's result.
- Every query that runs at the same time takes a database connection, and the app has 10
  of them for all visitors. Two or three together are fine; twenty are not. See
  [Connecting](database.md#connecting) to change the number.
- Inside a transaction, queries always run one after the other, because a transaction has
  one connection.

## A long list

Don't start hundreds of things together. `buffered` runs a few at a time, and the results
keep the order of the list:

```rust
use chyabrung::stream::{self, StreamExt, TryStreamExt};

async fn sizes(Json(names): Json<Vec<String>>) -> Result<Json<Vec<usize>>> {
    let sizes: Vec<usize> = stream::iter(names)
        .map(|name| async move { load_size(name).await })
        .buffered(5)                                // 5 at a time
        .try_collect()                              // stops at the first error
        .await?;
    Ok(Json(sizes))
}
```

`buffer_unordered(5)` is a little faster and gives the results as they come in. For
requests to other services, see [HTTP client](http-client.md#many-requests-at-once).

## Work after the answer

`task::spawn` starts work and doesn't wait for it, so the visitor gets the answer at once:

```rust
use chyabrung::task;

async fn show(post: Post) -> Json<Post> {
    let id = post.id;
    task::spawn(async move {
        if let Err(e) = count_view(id).await {
            tracing::warn!("could not count the view: {e}");
        }
    });
    Json(post)
}
```

Models and the cache work inside it as in the handler. With `tokio::spawn` they might
not find the database of your app.

- Nobody sees an error in the task, so log it yourself.
- When the app stops or restarts, unfinished tasks are lost, and they are never tried again.

So use it only for work that may get lost. For an email, an invoice or an
import, use a [job](jobs.md): jobs can be stored, and they run again when they fail. For
work at fixed times, there is [scheduling](scheduling.md).

You can also wait for a task later:

```rust
use chyabrung::task;

async fn report() -> Result<String> {
    let report = task::spawn(build_report());       // starts now
    let title = load_title().await?;
    let report = report.await??;                    // wait for it
    Ok(format!("{title}: {report}"))
}
```

There are two `?`: the first is for a task that panicked, the second for an error your
code returned.

## Slow calculations

The server switches to other visitors only at an `.await`. Code that calculates for a long
time, such as resizing images or reading a huge file, has none, and holds up others.
As a rule of thumb, move anything that takes longer than about 50 milliseconds to a
thread of its own:

```rust
async fn thumbnail(body: String) -> Result<String> {
    let small = tokio::task::spawn_blocking(move || shrink(&body)).await??;
    Ok(small)
}
```

Load what you need from the database before, and pass it in with `move`: models don't work
in there.

The same goes for waiting. Never use `std::thread::sleep` in a handler:

```rust
async fn wait() -> &'static str {
    tokio::time::sleep(2.seconds()).await;          // others go on
    "Done"
}
```

## Don't wait forever

Give up on something that takes too long:

```rust
async fn weather() -> Result<String> {
    match tokio::time::timeout(3.seconds(), load_weather()).await {
        Ok(weather) => weather,
        Err(_) => Err(Error::unavailable("The weather service is slow. Please try again.")),
    }
}
```

To limit all requests, add the [middleware](middleware.md#built-in-middleware)
`timeout(30.seconds())`.

## Sharing a value between requests

Put the value in a type of your own and register it with `.state(...)`. Because
many requests use it at the same time, wrap what changes in a `Mutex`: it lets one in at
a time.

```rust
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Recent(Arc<Mutex<Vec<String>>>);

async fn search(State(recent): State<Recent>, Path(word): Path<String>) -> Json<Vec<String>> {
    let mut words = recent.0.lock().unwrap();
    words.push(word);
    Json(words.clone())
}

fn app() -> App {
    App::new()
        .state(Recent::default())
        .routes(|route| {
            route.get("/search/{word}", search);
        })
}
```

Don't `.await` while you hold the lock: Rust refuses to compile such a handler. Take what
you need out first, or use `tokio::sync::Mutex`.

Such a value lives in one server and is gone after a restart. When it must last, or you have
several servers, use the [cache](cache.md) or the database.

## Two visitors change the same thing

Two people buy the last ticket at the same moment. Both requests read `1`, and both
write `0`: one ticket is sold twice. This code has that mistake:

```rust
async fn buy(ticket: Ticket) -> Result<String> {
    if ticket.left == 0 {
        return Err(Error::conflict("Sold out"));
    }
    Ticket::query().where_("id", ticket.id).update(&json!({ "left": ticket.left - 1 })).await?;
    Ok("Enjoy the show!".into())
}
```

Let the database check and change the number in one step:

```rust
async fn buy(db: Db, ticket: Ticket) -> Result<String> {
    let changed = db.table("tickets")
        .where_("id", ticket.id)
        .where_op("left", ">", 0)
        .decrement("left", 1)
        .await?;
    if changed == 0 {
        return Err(Error::conflict("Sold out"));
    }
    Ok("Enjoy the show!".into())
}
```

When there is more to check than one query can do, use a transaction and
[lock the row](query-builder.md#locking-rows). For values that may exist only once, such
as an email address, make the column unique: the second visitor then gets a `409`.

When one visitor sends the same request twice, use [`idempotency()`](idempotency.md).

## One at a time

A cache lock lets one request or job do something while the others wait or skip it:

```rust
async fn import() -> Result<String> {
    let done = Cache::lock("import", 10.minutes())?
        .get(|| async { import_products().await })
        .await?;
    match done {
        Some(count) => Ok(format!("{count} products")),
        None => Err(Error::conflict("An import is already running")),
    }
}
```

The `10.minutes()` free the lock if the server crashes, so choose more than the work takes.
With several servers, they must share a cache store such as Redis or the database. See
[Locks](cache.md#locks).

## Testing

Send several requests together to see that your code can take it:

```rust
#[chyabrung::test]
async fn the_last_ticket_is_sold_once() {
    let app = TestClient::new(app().await);

    let (a, b) = chyabrung::task::join!(
        app.post("/tickets/1/buy").send(),
        app.post("/tickets/1/buy").send(),
    );

    let mut answers = [a.status.as_u16(), b.status.as_u16()];
    answers.sort();
    assert_eq!(answers, [200, 409]);
}
```
