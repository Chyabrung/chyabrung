# Testing: getting started

A test is a function that uses your app and checks the answer. Everything you need is in
Chyabrung: requests, databases, fakes, snapshots, WebSockets, load tests and a real
browser.

A new app has `chyabrung-testing` and its first tests in `tests/app.rs`. In an older app,
add it with `chy add testing`.

## Your first test

```rust
use chyabrung::prelude::*;
use chyabrung_testing::{test_db_with, TestClient};

#[chyabrung::test]
async fn creating_a_post() {
    let db = test_db_with(&my_app::migrator().unwrap()).await;
    let c = TestClient::new(my_app::app(db, Key::generate()));

    c.post("/api/posts")
        .json(&json!({ "title": "Hello", "body": "World" }))
        .send()
        .await
        .assert_status(201)
        .assert_json_path("title", "Hello");

    c.get("/posts").html().send().await.assert_ok().assert_see("Hello");
}
```

`chy make:resource` writes tests like this one for you.

## Which kind of test?

| I want to test | Use | Guide |
|---|---|---|
| one function | `#[test]` | [below](#unit-tests) |
| a page or an API route | `client.get("/posts")` | [Requests](testing-requests.md) |
| what is saved | `test_db_with(..)` and factories | [Databases](testing-database.md) |
| mail, jobs, files, other services, time | fakes and `travel` | [Fakes and time](testing-fakes.md) |
| a live page | `client.live("/todos")` | [Live pages and messages](testing-live.md) |
| messages between services | `client.message("orders.paid")` | [Live pages and messages](testing-live.md#messages-between-services) |
| that a whole page stays the same | `.assert_snapshot("home")` | [Snapshots](testing-snapshots.md) |
| clicking and typing, scripts, accessibility | `client.visit("/login")` | [Browser](testing-browser.md) |
| a WebSocket | `client.socket("/chat")` | [WebSockets and real servers](testing-sockets.md) |
| how fast it is with many visitors | `.load().users(50)` | [Load tests](testing-load.md) |
| that it asks the database too often | `.assert_max_queries(3)` | [Requests](testing-requests.md#database-queries) |

Most of your tests should send requests: they take milliseconds and test the route, the
validation, the database and the view together. Add a few browser tests for what matters
most, such as logging in and paying.

## Running tests

```sh
chy test                      # every test
chy test posts                # tests whose name contains "posts"
chy test --update-snapshots   # save the snapshots again
chy test --release            # build like for production, for load tests
chy test --coverage           # how much of the code the tests cover
chy test -- --nocapture       # also show what the tests print
```

Coverage needs two tools, installed once:

```sh
rustup component add llvm-tools
cargo install cargo-llvm-cov
```

## Unit tests

A function without a database or requests needs only Rust's own `#[test]`, in the same file:

```rust
fn with_tax(cents: i64) -> i64 {
    cents * 113 / 100
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_the_tax() {
        assert_eq!(with_tax(1000), 1130);
    }
}
```

## Tests that wait

Use `#[chyabrung::test]` for an `async fn`. Each of these tests also gets:

- its own empty cache in memory, whatever `CACHE_STORE` says;
- its own [clock](testing-fakes.md#time), which you can move;
- its own [fakes](testing-fakes.md), which end with the test.

So tests can run at the same time without getting in each other's way. Arguments go to
`tokio::test`: `#[chyabrung::test(flavor = "multi_thread")]`.
