# Testing WebSockets and real servers

## WebSockets

`client.socket(path)` starts your app on a free port and connects to a
[WebSocket](realtime.md):

```rust
#[chyabrung::test]
async fn the_chat_answers() {
    let c = TestClient::new(app());

    let mut chat = c.socket("/chat").await;
    chat.send("hello").await;
    chat.assert_see("echo: hello").await;
}
```

| Call | Does |
|---|---|
| `send("text")`, `send_json(&value)` | sends a message |
| `receive().await` | the next message, or `None` when the app closed the connection |
| `receive_json::<T>().await` | the next message, read as JSON |
| `assert_see("text")` | waits for a message with this text |
| `assert_closed()` | waits until the app closes the connection |

Each waits up to 5 seconds. The cookies of the client are sent along, so log in first for a
route that needs it.

Several visitors are several sockets. Do they share something that lives in your app, such as
a chat room? Then make them with the same client:

```rust
let mut ann = c.socket("/chat").await;
let mut ben = c.socket("/chat").await;
ann.send("Hi Ben").await;
ben.assert_see("Hi Ben").await;
```

## A real server

Most tests don't need one. For a program or library that has to connect to your app, start it
on a free port:

```rust
let server = c.serve().await;
let answer = client::get(server.url("/health")).await.unwrap();
assert!(answer.successful());
```

`server.address()` is the address with the port. The app stops when `server` goes out of
scope, so keep it in a variable. The fakes, the cache and the clock of the test work there
too, except for HTTP/2 connections.
