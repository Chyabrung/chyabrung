# Errors between services

## Questions

Return an [error](error-handling.md) from a handler as you would for a route:

```rust
async fn find(Json(id): Json<i64>) -> Result<Order> {
    Order::find(id).await       // 404 when there is none
}
```

It arrives at the service that asked, so `?` is often all you need:

```rust
let order: Order = service::ask("orders.find", 7).await?;
```

| What happened | The error of `ask` |
|---|---|
| the handler refused: `404`, `422`, ... | the same status, message and details |
| the handler failed: `500` | `502` |
| nobody answered in time | `504` |
| nobody listens, or the message server is down | `503` |

In production, the message of a `500` stays in the log of its own service. Others only
learn that it failed.

To go on without the answer:

```rust
let left: Option<i64> = match service::ask("stock.left", book.id).timeout(1.seconds()).await {
    Ok(left) => Some(left),
    Err(e) => {
        tracing::warn!("no stock: {e}");
        None
    }
};
```

## Events that fail

Nobody waits for an event, so it is tried again: 3 times, after 1 second, then 2. Data that
was refused (`4xx`, such as failed [validation](services-validation.md)) is not tried again,
because it would be refused again.

```rust
Service::new("orders", messages::messages)
    .tries(5)
    .retry_after(10.seconds())      // 10, 20, 40, 80 seconds
    .on_failed(gave_up)
```

`on_failed` runs when an event is given up. Keep it, or tell somebody:

```rust
use chyabrung::service::Failed;

async fn gave_up(failed: Failed) -> Result<()> {
    LostEvent::create(data! {
        name: failed.message.name.clone(),
        data: String::from_utf8_lossy(&failed.message.data).to_string(),
        error: failed.error,
    })
    .await?;
    Ok(())
}
```

One event can have a number of its own: `messages.on("orders.paid", pack).tries(10)`.

For work that takes minutes, or must be tried for hours, let the handler start a
[job](jobs.md).

## The same event twice

After a crash, Redis, RabbitMQ and Kafka deliver an event again, because they can't know how
far you got. If two handlers listen to the same event, both run again. So write handlers
that may run twice:

```rust
async fn pack(Json(input): Json<OrderId>) -> Result<()> {
    let mut order = Order::find(input.order).await?;
    if order.packed_at.is_some() {
        return Ok(());
    }
    order
        .edit(|order| {
            order.packed_at = Some(now().timestamp());
            Ok(())
        })
        .await
}
```

Or remember the id of the message, which stays the same:

```rust
async fn pack(message: Message, Json(input): Json<OrderId>) -> Result<()> {
    if !Cache::add(&format!("packed:{}", message.id()), true, 7.days()).await? {
        return Ok(());
    }
    // ...
    Ok(())
}
```

## One place for all errors

A [middleware](services-middleware.md#around-a-handler) sees every error of your handlers and
can change it.
