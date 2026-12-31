# Microservices

One app is the easiest to build and run. When parts of it need their own team,
their own servers or their own release day, split them into **services** that
send each other messages:

- **Ask** a question and wait for the answer: "what does order 7 cost?"
- **Emit** an event and move on: "order 7 was paid." Every service that wants to
  know hears it.

```sh
chy make:messages
```

This creates `src/messages.rs`, adds it to your app and turns on the `services` feature.

## Handle messages

```rust
// src/messages.rs
use chyabrung::prelude::*;

pub fn messages(messages: &mut Messages) {
    messages.answer("orders.total", total);
    messages.on("orders.paid", pack);
}

#[derive(Deserialize)]
pub struct OrderId {
    pub order: i64,
}

async fn total(Json(input): Json<OrderId>) -> Result<Json<i64>> {
    let order = Order::find(input.order).await?;
    Ok(Json(order.total))
}

async fn pack(Json(input): Json<OrderId>) -> Result<()> {
    println!("Packing order {}", input.order);
    Ok(())
}
```

```rust
// src/lib.rs
App::new()
    .routes(routes::routes)
    .service(Service::new("orders", messages::messages))
```

Handlers work like those of routes: they take a `Json<T>` or a
[validated input](services-validation.md), `State`, `Auth` and the other
[extractors](extractors.md), and return a model, `Json`, text or a `Result`.

`"orders"` is the name of your service. Run as many copies of it as you like:
each message goes to **one** of them.

## Send messages

From any handler, [job](jobs.md) or [task](scheduling.md):

```rust
let total: i64 = service::ask("orders.total", data! { order: 7 }).await?;

service::emit("orders.paid", data! { order: 7 }).await?;
```

The data can be anything that becomes JSON: `data!`, a model, a number, `()`.

| Option | What it does |
|---|---|
| `.timeout(3.seconds())` | how long to wait (10 seconds if you leave it out) |
| `.header("authorization", token)` | sends an extra value along |
| `.via("stock")` | uses another [connection](#more-than-one-connection) |
| `.key(order.id.to_string())` | only `emit`: keeps the order of events [on Kafka](services-kafka.md) |

> **Changed something in the database? Emit after the transaction**, not inside
> it. Otherwise others hear about an order that may still be undone.

## Choose a message server

Without a server, messages stay inside your app. That is enough to start, and for
tests. To reach other apps, install a server and put its address into `.env` of
every app:

```ini
MESSAGES_URL=redis://127.0.0.1:6379
```

Your code stays the same with all of them:

| Server | Feature | Good for | Events sent while a service is down |
|---|---|---|---|
| [Redis](services-redis.md) | `chy add redis` | you already have it for the cache | arrive later |
| [NATS](services-nats.md) | `chy add nats` | many small, fast messages | are lost |
| [RabbitMQ](services-rabbitmq.md) | `chy add rabbitmq` | work that must not get lost | arrive later |
| [Kafka](services-kafka.md) | `chy add kafka` | a large stream of events, in order | arrive later |
| [MQTT](services-mqtt.md) | `chy add mqtt` | devices and sensors | are lost |
| [gRPC](services-grpc.md) | `chy add grpc` | questions to services in other languages, without a server between | no events |

Not sure? Take Redis. For something else, [write your own](services-transports.md).

Add the feature `services` as well, if `chy make:messages` has not done it already
(`nats`, `rabbitmq`, `kafka`, `mqtt` and `grpc` include it).

## Names

Use words with a dot between them: `orders.paid`. Give a question and an event names
of their own. Names that begin the same go in a group:

```rust
messages.prefix("orders").group(|messages| {
    messages.answer("total", total);
    messages.on("paid", pack);
});
```

`on` can listen to many events at once, with NATS, RabbitMQ, MQTT and inside one app:

```rust
messages.on("orders.*", note);       // orders.paid, orders.sent
messages.on("sensors.**", note);     // sensors.kitchen.temperature, ...
```

`*` stands for one word, `**` for everything that follows. Take a `Message` to
see which event it was:

```rust
use chyabrung::service::Message;

async fn note(message: Message) -> Result<()> {
    println!("{} ({}): {:?}", message.name, message.id(), message.json::<serde_json::Value>()?);
    Ok(())
}
```

## Apps that only send

They need no `.service(...)`: `MESSAGES_URL` is enough.

## More than one connection

```rust
App::new()
    .service(Service::new("orders", messages::messages))
    .service(Service::client("sensors").url("mqtt://127.0.0.1:1883"))
```

`service::ask` and `service::emit` use the first one. Choose another with `.via("sensors")`.

## Options of a service

| Method | What it does |
|---|---|
| `.url("nats://...")` | an address of its own, instead of `MESSAGES_URL` |
| `.at_once(100)` | how many questions, and how many events, are handled at the same time (50) |
| `.tries(5)`, `.retry_after(5.seconds())`, `.on_failed(handler)` | [retries of events](services-errors.md#events-that-fail) |
| `.middleware(...)` | runs [for every message](services-middleware.md) |

When the app stops, it takes no more messages and finishes those it has. When the
connection is lost, it connects again by itself.

## Tests

`client.message(...)` calls a handler as if another service sent the message.
`service::fake()` keeps what your app sends, and answers its questions:

```rust
#[chyabrung::test]
async fn paying_tells_the_others() {
    let sent = service::fake().with("orders.total", 12);
    let client = TestClient::new(app());

    client.post("/orders/7/pay").send().await.assert_ok();
    sent.assert_emitted("orders.paid");

    client.message("orders.paid").json(&json!({ "order": 7 })).send().await.assert_ok();
}
```

There are also `with_error(name, error)`, `assert_emitted_with(name, |data| ...)`,
`assert_not_emitted`, `assert_nothing_emitted` and `assert_asked`.
