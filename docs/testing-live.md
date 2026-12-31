# Testing live pages and messages

## Live pages

Open a [live page](live.md) with `client.live(path)`, then do what a visitor does:

```rust
#[chyabrung::test]
async fn adds_a_todo() {
    let c = TestClient::new(app());

    c.live("/todos").await
        .set("title", "Milk")
        .call("add", ()).await
        .assert_see("Milk");
}
```

| Call | Is like |
|---|---|
| `.set("title", "Milk")` | typing in the input with `chy:model="title"` |
| `.call("add", ()).await` | clicking the button with `chy:click="add"` |
| `.call("delete", 5).await` | an action with one value |
| `.call("move_to", (5, "done")).await` | an action with several |
| `.refresh().await` | `chy:model.live`: sends what was `set`, without an action |

After each step, check the page with `assert_see`, `assert_dont_see`, `assert_ok`,
`assert_status(403)` or `assert_redirect("/done")`. Everything else is in `.response`, the
same as for [any request](testing-requests.md#checking-the-answer).

These tests don't run JavaScript. To see a page react in a real browser, use a
[browser test](testing-browser.md).

## Messages between services

`client.message(name)` sends a message to your own [handlers](services.md), as if another
service sent it. No message server is needed:

```rust
#[chyabrung::test]
async fn tells_the_total_of_an_order() {
    let c = TestClient::new(app());

    c.message("orders.total")
        .json(&json!({ "order": 7 }))
        .send()
        .await
        .assert_ok()
        .assert_json(json!(12));
}
```

Validation and middleware run as usual:

```rust
c.message("orders.total").json(&json!({})).send().await.assert_invalid("order");
```

For an event with several handlers, the answer is that of the first one that fails.

To check what your app sends to others, use [`service::fake()`](testing-fakes.md#other-services).
