# Testing requests

`TestClient` sends requests to your app without a server or a port, so a test takes
milliseconds.

```rust
use chyabrung::prelude::*;
use chyabrung_testing::TestClient;

#[chyabrung::test]
async fn the_home_page_opens() {
    let c = TestClient::new(app());
    c.get("/").html().send().await.assert_ok().assert_see("Welcome");
}
```

## Sending

Start with `get`, `post`, `put`, `patch` or `delete`, and end with `.send().await`. In between:

| Call | Does |
|---|---|
| `.json(&value)` | sends JSON |
| `.form(&value)` | sends a form |
| `.field("title", "Hi")` | adds a text to a form with files |
| `.attach("photo", TestFile::image("me.png"))` | adds a file |
| `.body(bytes)` | sends anything else |
| `.html()` | asks for a page, like a browser |
| `.header(name, value)` | sets a header |
| `.bearer(token)` | sends an API token or JWT |
| `.csrf()` | sends the CSRF token |
| `.acting_as(identity)` | is this user, without logging in |
| `.host("acme.example.com")` | asks this host ([tenancy](tenancy.md)) |
| `.with_ip([203, 0, 113, 7])` | comes from this address |
| `.extension(value)` | adds a request extension |

A test file can also have your own contents, `TestFile::new("a.csv", "id,name")`, or come
from the disk, `TestFile::from_path("tests/fixtures/a.pdf")`.

## Checking the answer

| Call | Checks |
|---|---|
| `assert_ok()` | the status is 200 to 299 |
| `assert_status(201)` | exactly this status |
| `assert_not_found()`, `assert_unauthorized()`, `assert_forbidden()` | 404, 401, 403 |
| `assert_see("text")`, `assert_dont_see("text")` | what the body contains |
| `assert_redirect("/login")` | it goes to this address |
| `assert_header(name, value)` | a header |
| `assert_json(value)` | the whole JSON |
| `assert_json_path("data.0.name", "Ann")` | one value in the JSON |
| `assert_invalid("title")` | validation refused this field |
| `assert_snapshot("name")` | it is the same as [last time](testing-snapshots.md) |

They can follow each other, and show the body when they fail. To check something else, read
the answer with `.text()`, `.json::<T>()` or `.header(name)`.

## Validation

```rust
c.post("/api/posts")
    .json(&json!({ "title": "" }))
    .send()
    .await
    .assert_invalid("title");
```

## Logged-in users

`acting_as` skips the login. For `Auth<User>`, give the id of a user in the database:

```rust
let user = User::factory().create(&db).await.unwrap().remove(0);

c.get("/profile")
    .acting_as(Identity::new(user.id.to_string()))
    .send()
    .await
    .assert_ok()
    .assert_see(&user.name);
```

Test also who may *not* do something:

```rust
c.delete("/posts/1").send().await.assert_unauthorized();
```

## Cookies, sessions and CSRF

The client keeps cookies, so sessions and flash messages work from one request to the
next. `c.cookie("name")` reads one and `c.clear_cookies()` forgets them all.

For routes with [CSRF protection](auth.md#in-tests), open a page first and add `.csrf()`:

```rust
c.get("/posts/create").send().await.assert_ok();
c.post("/posts").csrf().form(&json!({ "title": "Hello" })).send().await;
```

## Database queries

Check that a page does not ask the database the same thing again and again:

```rust
c.get("/posts").send().await
    .assert_no_repeated_queries()
    .assert_max_queries(3);
```

See [Performance](performance.md#in-tests).
