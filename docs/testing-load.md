# Load tests

How fast is a page when many people open it at once? Add `.load()` to any request:

```rust
#[chyabrung::test(flavor = "multi_thread")]
async fn the_posts_page_is_fast() {
    let c = TestClient::new(app());

    let report = c.get("/posts").load().users(50).requests(2_000).run().await;
    println!("{report}");

    report.assert_no_errors().assert_p95(100.milliseconds());
}
```

```sh
chy test posts_page --release -- --nocapture
```

```text
requests    2000 in 412.6ms, 0 failed
per second  4847
times       50% 9.1ms   95% 17.8ms   99% 24.3ms   slowest 31.0ms
```

(The numbers are an example. Yours depend on your computer.)

- `flavor = "multi_thread"` uses all processors, as your app does in production.
- `--release` builds the app like for production. Without it, Rust code is many times slower.
- `--nocapture` shows what the test prints.

## Settings

| Call | Does | Without it |
|---|---|---|
| `.users(50)` | visitors at the same time, each with their own cookies | 10 |
| `.requests(2_000)` | requests of all visitors together | 1,000 |
| `.during(10.seconds())` | sends for this long instead | |

Everything you can [add to a request](testing-requests.md#sending) works too:

```rust
c.post("/api/orders").bearer(&token).json(&order).load().users(20).run().await;
```

## Checks

| Call | Checks |
|---|---|
| `assert_no_errors()` | no answer had a status of 400 or more |
| `assert_p95(100.milliseconds())` | 95 of 100 requests were at most this slow |
| `assert_per_second(1_000)` | at least this many answers per second |

For your own checks there are `requests()`, `errors()`, `per_second()`, `percentile(99.0)`,
`took` and `statuses`, which has how often each status came.

## Good to know

- Choose limits with room to spare. A test that fails because the computer was busy helps
  nobody.
- Are the answers `429`? Your [rate limit](rate-limiting.md) works. Test the app without it.
- SQLite in memory is not your real database. Use [the same kind as in
  production](testing-database.md#the-same-database-as-in-production).
- The requests go straight to your app, without a network. To test a server that is online,
  use a tool such as `oha`, and only on servers that are yours. See
  [Benchmarks](benchmarks.md#http-load-test-oha).
