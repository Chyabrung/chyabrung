# Snapshot tests

A snapshot is a saved answer. The first run saves it, and every later run compares: did
anything change that you did not mean to change?

```rust
#[chyabrung::test]
async fn the_home_page_stays_the_same() {
    let c = TestClient::new(app());
    c.get("/").html().send().await.assert_snapshot("home");
}
```

The first `chy test` writes `tests/snapshots/home.snap`. Look at the file: is it right? Then
commit it with your code.

## When something changes

The test fails and shows the difference:

```text
`home` is not what it was (- saved, + now):

  <main>
- <h1>Welcome</h1>
+ <h1>Welcom</h1>
  </main>
```

A mistake? Fix it. Did you mean to change it? Save the new answer:

```sh
chy test --update-snapshots
chy test home --update-snapshots   # only tests with "home" in their name
```

Look at the changed files before you commit them.

## Values that are always different

Ids and times would change the snapshot on every run. Leave them out with `hide`, which
works on JSON at any depth:

```rust
c.get("/api/posts/1").send().await
    .hide("id")
    .hide("created_at")
    .assert_snapshot("post");
```

The CSRF token and the state of a live page are left out by themselves. For times in HTML,
stop the clock with [`travel_to`](testing-fakes.md#time).

## Other texts

`assert_snapshot` saves any text, such as a mail:

```rust
use chyabrung_testing::assert_snapshot;

let mail = mailer.sent().remove(0);
assert_snapshot("mail/welcome", mail.html.unwrap());
```

A `/` in the name makes a folder. Each snapshot needs a name of its own.

## On GitHub

Where the variable `CI` is set, as on GitHub, a missing snapshot fails the test instead of
being saved. So you notice when you forgot to commit one.
