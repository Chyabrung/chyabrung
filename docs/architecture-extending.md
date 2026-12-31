# Extending Chyabrung

Is something missing, or do you want it another way? Most parts can be added or replaced from
your app, without changing the framework.

## Which part?

| I want | Write | Guide |
|---|---|---|
| to do something before or after requests | an `async fn(Request, Next)` | [Middleware](middleware.md) |
| a new kind of argument for handlers | `FromRequestParts` | [Your own extractor](extractors.md#writing-your-own-extractor) |
| a new kind of answer | `IntoResponse` | [below](#a-new-kind-of-answer) |
| my own errors | an error type | [Your own error type](error-handling.md#your-own-error-type) |
| to do something when a model is saved | `ModelHooks` | [Models](models.md) |
| a filter or function in views | `Views::filter` | [Views](views.md) |
| another place for the cache | `CacheDriver` | [Your own kind of store](cache.md#your-own-kind-of-store) |
| another place for files | `storage::Driver` | [Your own kind of disk](storage.md#your-own-kind-of-disk) |
| another message server | `Transport` | [Your own transport](services-transports.md) |
| another check for `/_chy/health` | `App::health_check` | [Health check](deployment.md#health-check) |

Before you write a store or a disk, look at what is there: the cache, files, jobs and messages
each have several kinds to choose from already.

## A new kind of answer

A handler can return everything that is `IntoResponse`. For a type of your own, say how it
becomes an answer:

```rust
struct Csv(String);

impl IntoResponse for Csv {
    fn into_response(self) -> Response {
        ([("content-type", "text/csv; charset=utf-8")], self.0).into_response()
    }
}

async fn export() -> Csv {
    Csv("id,name\n1,Ann\n".into())
}
```

## A part you can share

Does an extension need several of these, such as a service, a middleware and routes? Put them
in one function that takes the app and gives it back:

```rust
pub fn with_reports(app: App, reports: Reports) -> App {
    app.state(reports)
        .middleware(count_visits)
        .routes(|route| {
            route.prefix("/reports").group(routes);
        })
}
```

```rust
let app = with_reports(app(db, key), Reports::new());
```

To use it in several apps, or to publish it, move the function to a crate of its own that
depends on `chyabrung`.

## Under the hood

Chyabrung stands on well-known Rust libraries, and you can use them next to it:

| For | Library |
|---|---|
| async tasks | [Tokio](https://tokio.rs) |
| HTTP | [Hyper](https://hyper.rs) |
| finding routes | [matchit](https://docs.rs/matchit) |
| databases | [SQLx](https://docs.rs/sqlx) |
| the syntax of views | [MiniJinja](https://docs.rs/minijinja) |
| JSON | [Serde](https://serde.rs) |
| logs | [tracing](https://docs.rs/tracing) |

With `db.pg_pool()` you get the SQLx pool of a PostgreSQL database, for what the query builder
can't do.

## Changing the framework itself

Missing a place to hook in? Open an [issue](https://github.com/Chyabrung/chyabrung/issues), or
read [Contributing](contributing.md). The code of each part is in `crates/`, as listed in the
[overview](architecture.md#the-crates).
