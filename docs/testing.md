# Testing

Add `chyabrung-testing` as a dev-dependency (features `db`, `auth`).

```rust
use chyabrung::prelude::*;
use chyabrung_testing::{test_db_with, TestClient};

#[chyabrung::test]
async fn creating_a_post() {
    let db = test_db_with(&my_app::migrator()).await;     // fresh in-memory SQLite, migrated
    let c = TestClient::new(my_app::app(db));

    c.post("/api/posts")
        .bearer(&token)
        .json(&json!({ "title": "Hello", "body": "World" }))
        .send()
        .await
        .assert_status(201)
        .assert_json_path("title", "Hello");

    c.post("/api/posts").json(&json!({ "title": "" })).send().await
        .assert_invalid("title");                       // 422 with a field error

    c.get("/").html().send().await.assert_ok().assert_see("Hello");
}
```

Requests run **in-process**: no ports and no network, so they take microseconds.

`#[chyabrung::test]` works like `#[tokio::test]`, and it also gives each test:

- its own empty memory cache, whatever `CACHE_STORE` says;
- its own clock. Move it forward with `travel` instead of sleeping:

```rust
use chyabrung_testing::travel;

#[chyabrung::test]
async fn reports_expire() {
    Cache::put("report", 1, 10.minutes()).await.unwrap();
    travel(11.minutes());
    assert!(Cache::missing("report").await.unwrap());
}
```

Arguments go to `tokio::test`: `#[chyabrung::test(flavor = "multi_thread")]`.

## Request builder

`get`, `post`, `put`, `patch`, `delete`, then `.header(k, v)`, `.bearer(token)`,
`.json(&v)`, `.form(&v)`, `.body(bytes)`, `.html()` (browser `Accept`),
`.host("acme.example.com")` (tenancy), `.extension(value)`, and
`.acting_as(identity)` (skip auth; for `Auth<User>` pass `Identity::new(user.id.to_string())`). Finish with `.send().await`.

The client keeps a **cookie jar**, so sessions, flash messages and CSRF
cookies carry across requests just like in a browser.

## Assertions

`assert_status(code)`, `assert_ok()`, `assert_not_found()`, `assert_unauthorized()`,
`assert_forbidden()`, `assert_see(text)`, `assert_dont_see(text)`,
`assert_header(name, value)`, `assert_redirect(location)`, `assert_json(value)`,
`assert_json_path("data.0.name", value)` and `assert_invalid(field)`.
On failure they print the response body. Read the body with `.text()`,
`.json::<T>()` or `.header(name)`.

## Fakes

- Database: `test_db()` / `test_db_with(&migrator)`, plus [factories](migrations.md#factories).
- Mail: `Mailer::memory(..)`, then assert on `mailer.sent()`.
- Jobs: `Queue::memory()` (or a database queue on the test DB), then `worker.drain().await`.
- Cache: nothing to do; `#[chyabrung::test]` gives each test an empty one.
- Storage: `Storage::local(tempdir, "/storage")`.
- Time-sensitive JWTs: `Jwt::new(secret)?.ttl(..)`.

## Real servers

For protocol-level tests (WebSockets, HTTP/2), serve on an ephemeral port:

```rust
let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
let addr = listener.local_addr()?;
tokio::spawn(chyabrung::serve(listener, app.into_service()?, shutdown_future));
```
