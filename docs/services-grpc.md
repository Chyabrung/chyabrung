# gRPC

With gRPC, one service calls another directly, without a message server between them. Both
share a `.proto` file that says what can be asked. Take it when the other service
speaks gRPC already, often because it is written in another language.

```sh
chy add grpc
```

Nothing is generated, and you need no `protoc`: the file is read when the app starts.

```proto
// proto/orders.proto
syntax = "proto3";
package shop;

service Orders {
    rpc Find (FindOrder) returns (Order);
}

message FindOrder { int64 id = 1; }

message Order {
    int64 id = 1;
    string customer = 2;
    int64 total = 3;
}
```

## Answer

The name of a question is `package.Service/Method`:

```rust
use chyabrung::service::Grpc;

App::new().service(
    Service::new("orders", messages::messages)
        .transport(Grpc::serve("proto/orders.proto", "0.0.0.0:50051")),
)
```

```rust
// src/messages.rs
pub fn messages(messages: &mut Messages) {
    messages.prefix("shop.Orders/").group(|messages| {
        messages.answer("Find", find);
    });
}

#[derive(Deserialize)]
pub struct FindOrder {
    pub id: i64,
}

async fn find(Json(input): Json<FindOrder>) -> Result<Order> {
    Order::find(input.id).await
}
```

Handlers use your own types. Fields are matched by the names in the file, so a
[model](models.md) can be the answer. Fields that the file does not have, such as a
password, are left out.

If a method of your handlers is missing in the file, the app does not start and tells you
which ones there are.

> Port 50051 is not encrypted and has no login of its own. Open it only to your own
> servers, and check callers with a [guard](services-middleware.md#guards).

## Ask

```rust
App::new().service(
    Service::client("orders").transport(Grpc::connect("proto/orders.proto", "http://orders:50051")),
)
```

```rust
let order: Order = service::ask("shop.Orders/Find", data! { id: 7 }).via("orders").await?;
```

Use `https://` for an encrypted connection. Extra values from `.header(...)` travel as gRPC
metadata.

## Errors

Your errors become the gRPC codes that other languages expect, and theirs become yours:

| Yours | gRPC |
|---|---|
| `400`, `422` | `INVALID_ARGUMENT` |
| `401` | `UNAUTHENTICATED` |
| `403` | `PERMISSION_DENIED` |
| `404` | `NOT_FOUND` |
| `409` | `ALREADY_EXISTS` |
| `429` | `RESOURCE_EXHAUSTED` |
| `503` | `UNAVAILABLE` |
| other `5xx` | `INTERNAL` |

## What does not work

- **Events.** gRPC only has questions. `emit` asks and leaves out the answer. For events,
  add a [message server](services.md#choose-a-message-server).
- **Streams.** Only methods with one question and one answer.
