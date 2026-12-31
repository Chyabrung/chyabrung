# Middleware for messages

Everything that should happen before or after your handlers goes into
[middleware](middleware.md), the same kind that routes use. It can run for all messages, for a
group or for one:

```rust
Service::new("orders", messages::messages).middleware(log)
```

```rust
messages.prefix("admin").middleware(staff_only).group(|messages| {
    messages.answer("refund", refund);
});

messages.on("orders.paid", pack).middleware(only_in_nepal);
```

The order is: service, group, message, handler.

> `App::middleware` is for requests from browsers and does not run for messages. Add what you
> need, such as `authenticate()`, to the service too.

## Before every message

```rust
use chyabrung::service::Message;

async fn log(req: Request, next: Next) -> Response {
    if let Some(message) = Message::of(&req) {
        tracing::info!("{} {}", message.name, message.id());
    }
    next(req).await
}
```

The first middleware of the service sees every message first. It runs again when an event is
tried again.

## Guards

A guard lets a message through, or refuses it by returning an error:

```rust
async fn partners_only(req: Request, next: Next) -> Result<Response> {
    let key = std::env::var("PARTNER_KEY").unwrap_or_default();
    let given = req.headers().get("x-partner-key").and_then(|v| v.to_str().ok()).unwrap_or_default();
    if key.is_empty() || !chyabrung::auth::crypto::constant_time_eq(given, &key) {
        return Err(Error::forbidden("Not a partner"));
    }
    Ok(next(req).await)
}
```

```rust
service::ask("admin.refund", data! { order: 7 }).header("x-partner-key", key).await?
```

The guards of routes work too. Send the token of the user along, and `Auth` and `require_role` know
who it is:

```rust
Service::new("orders", messages::messages).middleware(authenticate())
```

```rust
messages.middleware(require_role("admin")).group(|messages| {
    messages.answer("orders.refund", refund);
});
```

```rust
service::ask("orders.refund", data! { order: 7 })
    .header("authorization", format!("Bearer {token}"))
    .await?
```

## Around a handler

Middleware also sees the answer. Measure how long it took:

```rust
async fn measure(req: Request, next: Next) -> Response {
    let started = std::time::Instant::now();
    let name = req.uri().path().trim_start_matches('/').to_string();
    let answer = next(req).await;
    tracing::info!("{name} took {:?}", started.elapsed());
    answer
}
```

Turn errors of a library into your own:

```rust
async fn friendly_errors(req: Request, next: Next) -> Response {
    let answer = next(req).await;
    if answer.status() == StatusCode::CONFLICT {
        return Error::conflict("Somebody else was faster. Please try again.").into_response();
    }
    answer
}
```

[`timeout(5.seconds())`](middleware.md) stops handlers that take too long.
