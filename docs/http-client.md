# HTTP client

Call other services and APIs from your app:

```rust
let user: GitHubUser = client::get("https://api.github.com/users/octocat").await?.json()?;
```

## Setup

```sh
chy add http-client
```

`client` is then part of `use chyabrung::prelude::*;`. Other names, such as
`Error` and `Backoff`, come from `chyabrung::http::client`:

```rust
use chyabrung::http::client::{self, Backoff, Error};
```

## Make requests

`get`, `post`, `put`, `patch`, `delete` and `head` start a request. Add what
it needs, then `.await` it:

```rust
let response = client::get("https://api.example.com/users").await?;
```

This sends the request and reads the whole answer. A `404` or `500` is still
an answer: `?` stops only when the server can't be reached or takes too long.
To stop at those too, see [Errors](#errors).

Requests work anywhere: in handlers, jobs and commands.

### The answer

```rust
#[derive(Deserialize)]
struct GitHubUser {
    login: String,
    public_repos: u32,
}

let user: GitHubUser = client::get("https://api.github.com/users/octocat").await?.json()?;
let any: serde_json::Value = client::get("https://api.github.com/zen").await?.json()?;
```

| | |
|---|---|
| `response.status()` | the status; compare it with a number: `== 404` |
| `response.successful()` | 2xx |
| `response.redirect()` | 3xx |
| `response.failed()` | 4xx or 5xx |
| `response.client_error()`, `.server_error()` | 4xx, 5xx |
| `response.json::<T>()?` | the body as a struct or `serde_json::Value` |
| `response.text()`, `.bytes()` | the body as text or bytes |
| `response.header("etag")`, `.headers()` | one header, or all |
| `response.url()` | the URL that answered, after redirects |
| `response.ensure_successful()?` | stop unless it is a 2xx |

## Send data

```rust
client::post(url).json(json!({ "name": "Ann" })).await?;            // JSON: json! or a Serialize struct
client::post(url).form([("name", "Ann"), ("role", "admin")]).await?; // an HTML form
client::post(url).body("hello", "text/plain").await?;                // text or bytes, with their type
client::put(url).body_file("storage/backup.zip", "application/zip").await?;  // read from disk while sending
```

Add to the query with pairs, `json!` or a struct. `None` values are left out:

```rust
client::get("https://api.example.com/users").query([("page", 2), ("per_page", 50)]).await?;
client::get("https://api.example.com/users").query(json!({ "role": "admin", "page": 2 })).await?;
```

All pairs in one list need the same type of value; for mixed types use
`json!`, or call `.query(...)` twice.

### Files

```rust
use chyabrung::http::client::Attachment;

client::post("https://api.example.com/reports")
    .attach("report", Attachment::from_path("storage/reports/q3.pdf"))
    .attach("data", Attachment::from_data(csv, "q3.csv"))
    .form([("quarter", "Q3")])
    .await?;
```

The type comes from the file name. Change either with `.named("other.pdf")`
and `.mime("application/pdf")`.

Pass on a file a visitor uploaded:

```rust
async fn update(form: UpdatePhoto) -> Result<NoContent> {
    client::post("https://api.example.com/photos").attach("photo", &form.photo).ensure_successful().await?;
    Ok(NoContent)
}
```

## Headers and login

```rust
client::get(url).header("x-tenant", "acme").await?;
client::get(url).headers([("x-tenant", "acme"), ("x-plan", "pro")]).await?;
client::get(url).accept_json().await?;                 // or .accept("text/csv")

client::get(url).token(&token).await?;                 // Authorization: Bearer ...
client::get(url).basic_auth("ann", "password").await?;
```

Setting a header again replaces it. Keep tokens in `.env` and read them
through [`chyabrung.toml`](configuration.md):

```toml
[services.github]
token = "${GITHUB_TOKEN}"
```

```rust
let token: String = config.require("services.github.token")?;
```

Tokens, cookies, passwords and the query never appear in logs and error
messages. For an address that is itself a secret, such as a chat webhook, add
`.redact_url()`: only the host is shown.

```rust
client::post(webhook_url).redact_url().json(json!({ "text": "Deployed" })).ensure_successful().await?;
```

## One service, many requests

Put what all requests to a service share in one function:

```rust
use chyabrung::http::client::{self, PendingRequest};

fn github(token: &str) -> PendingRequest {
    client::base_url("https://api.github.com").token(token).accept_json().ensure_successful()
}

let github = github(&token);
let me: Value = github.get("/user").await?.json()?;
let repos: Value = github.get("/user/repos").query([("sort", "updated")]).await?.json()?;
```

## Values in the URL

Don't build URLs with `format!` from what a user typed: `../admin` would lead
somewhere else. Name the value in the URL instead:

```rust
client::get("https://api.github.com/repos/{owner}/{repo}")
    .url_parameters([("owner", owner), ("repo", repo)])
    .await?;
```

A value is always one part of the path. To insert a whole address as it is,
write `{+name}`.

## Timeouts

A request may take 30 seconds, and connecting 10 seconds. Change it for one
request:

```rust
client::get(url).timeout(3.seconds()).await?;
```

or for [all requests](#settings).

## Retries

```rust
client::get(url).retry(3, 100.milliseconds()).await?;                       // 3 attempts in all
client::get(url).retry(5, Backoff::exponential(100.milliseconds())).await?; // waits 100, 200, 400, 800 ms
```

A request is tried again when the server can't be reached or the answer is
not a 2xx. When the last attempt fails, you get its error, so
`ensure_successful` isn't needed here.

Decide yourself what is worth another attempt (attempts count from 1):

```rust
client::get(url).retry(3, 1.seconds()).retry_when(|error, _attempt| matches!(error, Error::Connection(_))).await?;
```

Each attempt has its own `timeout`. Limit them all together, with the waits:

```rust
client::get(url)
    .timeout(2.seconds())
    .retry(5, Backoff::exponential(200.milliseconds()))
    .total_timeout(5.seconds())
    .await?;
```

When a busy server (`429` or `503`) says how long to wait with `Retry-After`,
the client waits at least that long. If that doesn't fit in the
`total_timeout` (or, without one, the `timeout`), it returns the error at once.

A server may have done its work before the connection broke. Retry only what
may safely run twice, or send an [idempotency key](idempotency.md#calling-other-services) if the service supports one.

## Errors

`ensure_successful` turns every answer that is not a 2xx into an error:

```rust
let user: Value = client::get(url).ensure_successful().await?.json()?;
```

Returned from a handler, an error is logged with the URL and the start of the
answer, and the visitor gets a `500`. To handle it yourself:

```rust
match client::get(url).ensure_successful().await {
    Ok(response) => Ok(Some(response.json()?)),
    Err(Error::Status(response)) if response.status() == 404 => Ok(None),
    Err(Error::Connection(error)) if error.is_timeout() => Err(chyabrung::Error::unavailable("Try again later")),
    Err(error) => Err(error.into()),
}
```

| Error | |
|---|---|
| `Error::Connection(e)` | no answer: not reachable, TLS failed, or too slow (`e.is_timeout()`) |
| `Error::Status(response)` | not a 2xx, with `ensure_successful` or `retry` |
| `Error::Decode(e)` | `json()` found something else than it was asked for |
| `Error::Invalid(e)` | the request can't be sent, such as a URL with a mistake |

## Many requests at once

```rust
use chyabrung::task;

let (user, repos) = task::try_join!(
    client::get("https://api.github.com/users/octocat"),
    client::get("https://api.github.com/users/octocat/repos"),
)?;
```

For a list, say how many may run at the same time. The answers keep the order:

```rust
use chyabrung::stream::{self, StreamExt};

let answers: Vec<_> = stream::iter(orgs)
    .map(|org| client::get("https://api.github.com/orgs/{org}").url_parameters([("org", org)]).send())
    .buffered(5)
    .collect()
    .await;
```

In a background task, use `chyabrung::task::spawn` instead of
`tokio::spawn`, so the task keeps the app's client and the fakes of a test.

## Streaming

`stream()` returns as soon as the headers arrive, and doesn't hold the body in
memory:

```rust
use chyabrung::stream::TryStreamExt;

let mut chunks = client::get(url).ensure_successful().stream().await?.chunks();
while let Some(chunk) = chunks.try_next().await? {
    file.write_all(&chunk).await?;
}
```

The answer has the same `status()`, `header()` and other checks. Read its body
once: with `chunks()`, `events()`, or `into_response().await?` for the rest at
once. The timeout applies to each piece, so a long download is fine as long as
data keeps coming.

### Server-sent events

Read events from a service and pass them on to the visitor:

```rust
async fn chat() -> Result<Sse> {
    let mut events = client::post("https://api.example.com/chat")
        .json(json!({ "stream": true }))
        .ensure_successful()
        .stream()
        .await?
        .events();

    Ok(Sse::channel(|sender| async move {
        while let Some(event) = events.try_next().await? {
            if event.data() == "[DONE]" {
                break;
            }
            let part: Value = event.json()?;
            sender.send(part["text"].as_str().unwrap_or_default()).await?;
        }
        Ok(())
    }))
}
```

An event has `data()`, `json()`, `name()` and `id()`.

## Settings

All requests share one client and its open connections. Register your own to
change its settings:

```rust
use chyabrung::http::client::Client;

App::new().state(
    Client::new()
        .timeout(10.seconds())
        .connect_timeout(3.seconds())
        .user_agent("shop/1.0")
        .before_sending(|request| request.header("x-app", "shop"))
        .after_response(|response| tracing::debug!("{}", response.status())),
)
```

Outside requests, such as in jobs, `Client::set_global(client)` does the same.

`before_sending` can change each request just before it goes out, and
`after_response` sees each answer; both run for every attempt. Change only
requests to one host like this:

```rust
.before_sending(|request| {
    if request.url().is_ok_and(|url| url.host_str() == Some("api.example.com")) {
        request.header("x-app", "shop")
    } else {
        request
    }
})
```

For proxies, certificates and redirects (up to 10 are followed),
`configure_transport` gives you the settings of
[reqwest](https://docs.rs/reqwest):

```rust
use chyabrung::http::client::{reqwest, Client};

Client::new().configure_transport(|t| t.redirect(reqwest::redirect::Policy::none()))
```

A single request has `configure_transport` too, but then it can't reuse open
connections.

### A client of its own

A service with its own settings can have its own client. Make it once, when
the app starts:

```rust
#[derive(Clone)]
pub struct Payments {
    client: Client,
}

impl Payments {
    pub fn new() -> Self {
        Self { client: Client::new().timeout(60.seconds()).user_agent("shop-payments/1.0") }
    }

    pub async fn charge(&self, cents: i64) -> Result<Value> {
        let request = self.client.post("https://api.example.com/charges").json(json!({ "amount": cents }));
        Ok(request.ensure_successful().await?.json()?)
    }
}

App::new().state(Payments::new())                 // then State<Payments> in handlers
```

## Logging

Every attempt is logged with its method, URL, status and time when you turn it
on in `.env`:

```dotenv
RUST_LOG=info,chyabrung::http::client=debug
```

## Testing

`client::fake()` answers requests without using the network:

```rust
#[chyabrung::test]
async fn shows_the_github_name() {
    let http = client::fake().with("api.github.com/*", json!({ "login": "octocat" }));

    let c = TestClient::new(my_app::app());
    c.get("/github").send().await.assert_ok().assert_see("octocat");

    http.assert_sent(|request| request.url() == "https://api.github.com/user");
}
```

Requests are faked for as long as you keep `http`, only in this test, and also
for clients of their own. It needs `#[chyabrung::test]`. Code that uses another
HTTP library is not affected.

The pattern may match anywhere in the URL; `*` is any text and the first
pattern that matches wins. Without a match, the answer is an empty `200`. The
answer can be:

```rust
client::fake()
    .with("a.example.com/*", 503)
    .with("b.example.com/*", "some text")
    .with("c.example.com/*", json!({ "id": 1 }))
    .with("d.example.com/*", client::response().status(201).header("x-id", "7").json(json!({ "id": 7 })))
    .with("e.example.com/*", client::failed_connection())
    .with("f.example.com/*", |request: &Request| {
        if request.has_header("authorization", "Bearer secret") { 200 } else { 401 }
    });
```

(`Request` is `chyabrung::http::client::Request`.)

### A different answer each time

```rust
client::fake().with(
    "api.example.com/*",
    client::sequence().push(client::failed_connection()).push(503).push(json!({ "ok": true })),
);
```

Retries run as usual but don't wait. When the answers are used up, requests
fail; `.when_empty(200)` sets the answer from then on.

### Streams

A faked body arrives line by line when the app uses `stream()`:

```rust
client::response().header("content-type", "text/event-stream").body("data: one\n\ndata: two\n\n")
```

### What was sent

```rust
http.assert_sent(|request| {
    request.method() == Method::POST
        && request.has_header("x-tenant", "acme")
        && request.data()["name"] == "Ann"
});
http.assert_sent(|request| request.has_file("report", "q3.pdf"));
http.assert_not_sent(|request| request.url().contains("/posts"));
http.assert_sent_count(2);
http.assert_nothing_sent();
```

A request has `method()`, `url()`, `header(name)`, `headers()`, `body()`,
`data()` (the JSON or form fields), `json::<T>()?` and `files()`.
`http.sent()` returns all requests, and `http.recorded()` each answered request
with its answer.

### No surprises

Fail requests you didn't expect instead of answering `200`:

```rust
client::fake().with("api.github.com/*", 200).prevent_stray_requests();
client::fake().allow_stray_requests(["http://127.0.0.1:5000/*"]);   // these really go out, others fail
```
