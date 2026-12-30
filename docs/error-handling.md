# Error handling

Things go wrong: a page doesn't exist, a form is filled in badly, the database is
down. Return an error from your handler, and Chyabrung turns it into the right
answer: a page for browsers, JSON for API clients.

```rust
async fn show(Path(slug): Path<String>) -> Result<View> {
    let post = Post::query().where_("slug", slug).first_or_fail().await?;   // 404 if missing
    Ok(view("posts.show", data! { post }))
}
```

Two things make this work:

- The handler returns `Result<...>`: either a value in `Ok`, or an error.
- `?` after a call means "if this failed, stop here and return the error".

`Result` and `Error` come with `use chyabrung::prelude::*;`.

## Returning an error

Pick the function that says what went wrong, and write a message for the visitor:

```rust
async fn cancel(order: Order) -> Result<Json<Order>> {
    if order.shipped {
        return Err(Error::conflict("This order is already on its way"));
    }
    Ok(Json(order))
}
```

| function | status | use it when |
|----------|--------|-------------|
| `Error::bad_request(message)` | 400 | the request makes no sense |
| `Error::unauthorized(message)` | 401 | the visitor must log in |
| `Error::forbidden(message)` | 403 | the visitor is logged in, but may not do this |
| `Error::not_found(message)` | 404 | it doesn't exist |
| `Error::conflict(message)` | 409 | it clashes with what is there already |
| `Error::unprocessable(message)` | 422 | the input is readable, but not acceptable |
| `Error::too_many_requests(message)` | 429 | the visitor must slow down |
| `Error::internal(message)` | 500 | something is wrong on your side |
| `Error::unavailable(message)` | 503 | it doesn't work right now, but will later |

For any other status, use `Error::new`:

```rust
use chyabrung::http::StatusCode;

async fn old_page() -> Result<String> {
    Err(Error::new(StatusCode::GONE, "This page was removed"))
}
```

**Visitors see the message of a 4xx error, also in production.** Don't put anything
secret in it. The message of a 5xx error is for you: in production, visitors only see a
general text such as "Internal Server Error".

## When a value is missing

`first()` gives an `Option`. Turn `None` into an error with `ok_or_else`:

```rust
async fn show(Path(slug): Path<String>) -> Result<Json<Post>> {
    let post = Post::query().where_("slug", slug).first().await?
        .ok_or_else(|| Error::not_found("We could not find that post"))?;
    Ok(Json(post))
}
```

If the general message is fine, `find(id)` and `first_or_fail()` do this for you. So does
a model as an argument (`post: Post`).

## Errors from other code

`?` also works on errors of the standard library and other crates. They become a `500`:

```rust
async fn prices() -> Result<String> {
    let text = std::fs::read_to_string("prices.csv")?;      // 500 if the file is missing
    Ok(text)
}
```

When another status fits better, change the error with `map_err`:

```rust
async fn age(Path(text): Path<String>) -> Result<String> {
    let age: u8 = text.parse().map_err(|_| Error::bad_request("The age must be a number"))?;
    Ok(format!("{age} years"))
}
```

To say what your code was doing, write your own message and keep the first error
with `with_source`. Both end up in the log:

```rust
async fn prices() -> Result<String> {
    std::fs::read_to_string("prices.csv")
        .map_err(|e| Error::internal("Could not read the price list").with_source(e))
}
```

## What visitors get

API clients get JSON, always in this form:

```json
{"error": {"status": 409, "code": "conflict", "message": "This order is already on its way"}}
```

Browsers get a page. A request counts as coming from a browser when its `Accept` header
has `text/html`.

| | development and testing | production |
|---|---|---|
| 4xx | your error page, with the message | the same |
| 5xx | a page with the message, the cause and the SQL queries | your error page, with a general text |

Without your own error pages, there is a simple built-in one.

### Your own error pages

A new app has two views for errors:

- `views/errors/404.chy.rs` is shown for a `404`. Any status can have its own file, such
  as `403.chy.rs` or `500.chy.rs`.
- `views/errors/error.chy.rs` is shown for every other status.

They get `status`, `message` and `details`:

```html
{% extends "layouts.app" %}

{% block content %}
    <h1>{{ status }}</h1>
    <p>{{ message }}</p>
    <a href="/">Go to the home page</a>
{% endblock %}
```

In development, a 5xx shows the page with the cause instead. To see your own page, start
the app with `APP_ENV=production`.

### A code and more data

A program that uses your API should not have to read the message. Give it a code, and
more data if it needs it:

```rust
async fn pay() -> Result<String> {
    Err(Error::unprocessable("This coupon has expired")
        .with_code("coupon_expired")
        .with_details(json!({ "expired_on": "2024-05-01" })))
}
```

```json
{"error": {"status": 422, "code": "coupon_expired", "message": "This coupon has expired",
  "details": {"expired_on": "2024-05-01"}}}
```

Visitors get the code and the details, so put no secrets in them. The details of a 5xx are
hidden in production, like its message; the code is always sent.

`with_header(name, value)` adds a header to the answer, and `with_status(status)` changes
the status.

## Form errors

Input that breaks a rule of your request type is a `422` by itself, and the visitor
goes back to the form. See [Validation](validation.md).

To show a message at a field from your own code, use `ValidationErrors`:

```rust
use chyabrung::ValidationErrors;

async fn redeem(Json(input): Json<Coupon>) -> Result<String> {
    if input.code != "SUMMER" {
        let mut errors = ValidationErrors::new();
        errors.add("code", "We don't know this coupon");
        return Err(errors.into());
    }
    Ok("Coupon added".into())
}
```

The view shows it with `{{ error("code") }}`.

## Database errors

These get a fitting status by themselves:

| what happened | status |
|---------------|--------|
| `find` or `first_or_fail` found no row | 404 |
| a value that must be unique exists already | 409 |
| a row refers to a missing row, or is still used by another one | 409 |
| the database can't be reached, or is too busy | 503 |
| anything else, such as a mistake in the SQL | 500 |

Inside a transaction, an error undoes everything the transaction did:

```rust
async fn order(db: Db) -> Result<String> {
    db.transaction(|_tx| async {
        Order::create(&json!({ "shipped": false })).await?;
        Err::<(), _>(Error::conflict("Sold out"))            // the order is not saved
    }).await?;
    Ok("Thank you".into())
}
```

## Handling an error yourself

Sometimes an error should not end the request. Look at it with `match`:

```rust
async fn register(Json(input): Json<NewUser>) -> Result<String> {
    match User::create(&input).await {
        Ok(user) => Ok(format!("Welcome, {}", user.name)),
        Err(e) if e.status() == 409 => Ok("You already have an account. Please log in.".into()),
        Err(e) => Err(e),                                    // everything else as usual
    }
}
```

An error has `status()`, `code()`, `message()` and `details()`. To find out what caused it,
ask for the type:

```rust
async fn notes() -> Result<String> {
    let read = || -> Result<String> { Ok(std::fs::read_to_string("notes.txt")?) };
    match read() {
        Err(e) if e.is::<std::io::Error>() => Ok("No notes yet".into()),
        other => other,
    }
}
```

`e.downcast_ref::<std::io::Error>()` gives you the error itself.

If a failure doesn't matter for the visitor, write it to the log and go on:

```rust
async fn visit() -> Result<String> {
    if let Err(e) = count_visit().await {
        tracing::warn!("could not count the visit: {e}");
    }
    Ok("Hello".into())
}
```

Put `Result` or `Option` around an argument to handle its error too. `user: Option<Auth>`
is `None` for a guest, instead of a `401`.

## Your own error type

When a part of your app can fail in several ways, list them in an enum, and say once
which answer belongs to each:

```rust
enum OrderError {
    SoldOut,
    TooMany { limit: u32 },
}

impl From<OrderError> for Error {
    fn from(e: OrderError) -> Self {
        match e {
            OrderError::SoldOut => Error::conflict("Sold out").with_code("sold_out"),
            OrderError::TooMany { limit } => Error::unprocessable(format!("You can order {limit} at most")),
        }
    }
}

fn check(amount: u32, stock: u32) -> Result<(), OrderError> {
    if amount > 10 {
        return Err(OrderError::TooMany { limit: 10 });
    }
    if amount > stock {
        return Err(OrderError::SoldOut);
    }
    Ok(())
}

async fn buy() -> Result<String> {
    check(3, 2)?;                                            // 409 "Sold out"
    Ok("Thank you".into())
}
```

Don't implement `std::error::Error` for this type. Every type that has it already
becomes a `500`, so Rust refuses a second `From`.

## Panics

`unwrap()` and `expect()` stop the code with a panic when there is no value. The app keeps
running, the panic is logged, and the visitor gets a `500`. Still, use `?` in handlers: it
gives the right status and a useful message.

## Finding out what went wrong

Every 5xx is written to the log with its message and causes, while the visitor only sees
the general text. A 4xx is not logged as an error, because it is the visitor's mistake.
See [Logging](configuration.md#logging-and-tracing).

To send errors to another service, or to yourself, add a middleware:

```rust
use chyabrung::ErrorReport;

async fn report_errors(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let res = next(req).await;
    if let Some(report) = res.extensions().get::<ErrorReport>() {
        if report.status.is_server_error() {
            tell_team(format!("{path}: {}", report.message));
        }
    }
    res
}
```

Add it with `App::new().middleware(report_errors)`. The report holds the real message,
also in production, and the causes in `report.sources`.

## Pages that don't exist

An address without a route is a `404`, and shows your `404` page. For something else,
set a fallback in your routes:

```rust
fn routes(route: &mut Route) {
    route.fallback(|| async { Redirect::to("/") });
}
```

## Testing errors

```rust
#[chyabrung::test]
async fn unknown_posts_are_not_found() {
    let app = TestClient::new(app());

    app.get("/posts/nope").send().await
        .assert_not_found()
        .assert_json_path("error.code", "not_found");

    app.get("/posts/nope").html().send().await       // as a browser
        .assert_status(404)
        .assert_see("Page not found");
}
```

## Outside of requests

- [Jobs](jobs.md) that return an error run again, and are kept when they fail every time.
- [Scheduled tasks](scheduling.md) have `on_failure`.
- [Live pages](live.md) show the message of an error to the visitor.
- [HTTP client](http-client.md#errors) errors tell whether there was no answer or a bad one.
- [React components](react.md) and [Rust scripts](views.md#rust-scripts) get the message, and the
  messages per field, when they call your API.
