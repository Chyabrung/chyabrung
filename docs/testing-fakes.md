# Fakes and time

A test should not send real mail, call a real payment service or wait an hour. A fake takes
the place of the real thing and remembers what your app did. It ends with the test, and
other tests don't see it.

| Instead of | Use |
|---|---|
| sending mail | [`Mailer::memory(..)`](#mail) |
| notifying users | [`notification::fake()`](#notifications) |
| a job server | [`Queue::memory()`](#jobs) |
| requests to other websites | [`client::fake()`](#requests-to-other-websites) |
| files on disk or S3 | [`storage::fake("public")`](#files) |
| other services of yours | [`service::fake()`](#other-services) |
| the cache | nothing: [each test has its own](#cache) |
| waiting | [`travel(1.hour())`](#time) |

The fakes and `travel` need `#[chyabrung::test]`.

## Mail

```rust
let mailer = Mailer::memory("App <app@test>");
let c = TestClient::new(app().state(mailer.clone()));

c.post("/register").json(&json!({ "email": "ann@example.com" })).send().await.assert_ok();

let sent = mailer.sent();
assert_eq!(sent[0].to, ["ann@example.com"]);
assert_eq!(sent[0].subject, "Welcome!");
```

See [Mail](mail.md#testing).

## Notifications

```rust
let sent = notification::fake();

c.post("/orders/7/ship").send().await.assert_ok();

sent.assert_sent_to(&ann, "order_shipped");
```

See [Notifications](notifications.md#testing).

## Jobs

Put jobs in a queue in memory, and run them with `drain`:

```rust
let queue = Queue::memory();
queue.dispatch(SendReminder { user_id: 1 }).await.unwrap();

let worker = Worker::new(queue).register::<SendReminder>().state(mailer.clone());
assert_eq!(worker.drain().await.unwrap(), 1);
assert_eq!(mailer.sent().len(), 1);
```

See [Jobs](jobs.md).

## Requests to other websites

```rust
let http = client::fake().with("api.github.com/*", json!({ "login": "octocat" }));

c.get("/github").send().await.assert_ok().assert_see("octocat");

http.assert_sent(|request| request.url() == "https://api.github.com/user");
```

Also test what happens when the other side is broken: `.with("api.github.com/*", 503)`. See
[HTTP client](http-client.md#testing).

## Files

```rust
let disk = storage::fake("public").unwrap();

c.post("/avatar").attach("avatar", TestFile::image("me.png")).send().await;

disk.assert_exists("avatars/1.png").await;
```

See [File storage](storage.md#testing).

## Other services

```rust
let sent = service::fake().with("orders.total", 12);

c.post("/orders/7/pay").send().await.assert_ok();

sent.assert_asked("orders.total");
sent.assert_emitted("orders.paid");
```

| Call | Does |
|---|---|
| `.with("orders.total", 12)` | answers this question |
| `.with_error("orders.total", error)` | answers it with an error |
| `assert_asked(name)` | the app asked it |
| `assert_emitted(name)`, `assert_not_emitted(name)` | the app told the others, or not |
| `assert_emitted_with(name, \|data\| data["order"] == 7)` | with this data |
| `assert_nothing_emitted()` | the app told nobody anything |

To test the other direction, a message that comes *in*, use
[`client.message(..)`](testing-live.md#messages-between-services).

## Cache

Each test starts with an empty cache in memory, whatever `CACHE_STORE` says. There is
nothing to set up. See [Cache](cache.md#tests).

## Time

Move the clock instead of waiting:

```rust
use chyabrung_testing::travel;

#[chyabrung::test]
async fn reports_expire() {
    Cache::put("report", 1, 10.minutes()).await.unwrap();
    travel(11.minutes());
    assert!(Cache::missing("report").await.unwrap());
}
```

After `travel`, time stands still until `travel_back()`. There are also `travel_to(time)`,
`freeze_time()` and `freeze_second()`: see [Dates and times](time.md#testing). Sessions,
tokens, rate limits, jobs and models follow this clock too.
