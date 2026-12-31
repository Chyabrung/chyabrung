# Idempotency

A customer presses "Pay", the connection drops, and the app sends the request
again. Without protection, they pay twice. With `idempotency()`, the second
request gets the answer of the first, and your handler does not run again.

## Protect a route

```rust
route.post("/orders", store).middleware(idempotency());
```

The client makes a random key for each order and sends it in the
`Idempotency-Key` header. When it tries the same order again, it sends the
**same key**:

```js
const key = crypto.randomUUID();

const order = () =>
    fetch("/api/orders", {
        method: "POST",
        headers: { "Content-Type": "application/json", "Idempotency-Key": key },
        body: JSON.stringify({ book: 7 }),
    });

const answer = await order().catch(order);
```

Make the key when the customer starts the order, not inside the function that
sends it: a new key means a new order.

You can also protect a [group](routing.md) of routes. `GET` requests, and
requests without a key, run as usual.

## What a repeat gets

| The repeat | Answer |
|---|---|
| same key, same request | the first answer, with the header `Idempotent-Replayed: true` |
| the first one is still running | `409` with `Retry-After` |
| same key, but another path or other data | `422`: the client should make a new key |

- **Only successful answers are kept.** After an error (`4xx` or `5xx`) the key
  is free again, so the client can try once more. If your handler can fail
  halfway, use a [transaction](database.md#transactions-and-locking), so that nothing is
  left half done.
- **The work is finished even when the client hangs up.** The repeat then gets
  its answer.
- Cookies that your handler sets are not kept.
- An answer over 1 MB, or a stream, is not kept. A repeat gets a `409` and does
  not run again.

## Options

| Method | What it does |
|---|---|
| `.required()` | refuses requests without a key with a `400` |
| `.keep_for(7.days())` | how long an answer is kept (24 hours if you leave it out) |
| `.store(Cache::store("redis")?)` | keeps answers in another [cache store](cache.md#more-stores) |

```rust
route
    .post("/payments", pay)
    .middleware(idempotency().required().keep_for(7.days()));
```

## Whose key it is

Each user has keys of their own, so nobody can get an answer meant for somebody
else. For this, add `idempotency()` **after** `sessions(key)`, `authenticate()`
and guards such as `require_auth()`:

```rust
route
    .prefix("/api")
    .middleware(authenticate())
    .middleware(require_auth())
    .middleware(idempotency())
    .group(|route| {
        route.post("/orders", store);
    });
```

Visitors who are not logged in are told apart by their address. If theirs
changes between two tries, as on a phone that leaves the Wi-Fi, the repeat counts
as a new request.

## Where answers are kept

In the [cache](cache.md). The `memory` store belongs to one server and is empty
after a restart, so for orders and payments use [`database`](cache.md#database) or [`redis`](cache.md#redis):

```ini
CACHE_STORE=database
```

If the cache can't be reached, requests with a key get a `503`. Nobody could tell
whether they are repeats.

> **For payments, let the database check too.** A cache can be cleared, and a
> server can stop just before the answer is kept. Save the key or an order number
> in a unique column: a second insert then gets a `409`.

## Tests

```rust
#[chyabrung::test]
async fn an_order_sent_twice_is_made_once() {
    let client = TestClient::new(app());
    let send = || client.post("/orders").header("Idempotency-Key", "a").json(&json!({ "book": 7 })).send();

    send().await.assert_status(201);
    send().await.assert_status(201).assert_header("idempotent-replayed", "true");
}
```

## Calling other services

Many payment services accept the same header. Send one key for all
[retries](http-client.md#retries) of a request:

```rust
client::post("https://api.example.com/charges")
    .header("Idempotency-Key", format!("order-{}", order.id))
    .json(&json!({ "amount": order.total }))
    .retry(3, 1.seconds())
    .await?;
```
