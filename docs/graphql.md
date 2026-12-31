# GraphQL

With GraphQL, a client asks for exactly the fields it needs, in one request:

```graphql
{
    post(id: 1) {
        title
        author { name }
    }
}
```

It suits mobile apps and frontends that show the same data in many ways. For a
simple API, [JSON routes](resources.md) are less work.

```sh
chy add graphql
```

## Your first query

Write a struct whose `async fn`s are what clients can ask for, and give it a route:

```rust
use chyabrung::prelude::*;

pub struct Query;

#[graphql::object]
impl Query {
    async fn hello(&self, name: String) -> String {
        format!("Hello {name}")
    }
}
```

```rust
route.graphql("/graphql", GraphQL::new(Query));
```

Run `chy dev` and open `/graphql` in the browser. There you can write queries, with
suggestions and the documentation of your API:

```graphql
{ hello(name: "Ann") }
```

Names are written in `camelCase` for clients: `created_at` becomes `createdAt`.
A `///` comment above a method or field becomes its description.

## Models

Put `graphql` on a [model](models.md), and it can be returned from a query:

```rust
#[model(graphql)]
pub struct Post {
    pub id: i64,
    pub user_id: i64,
    pub title: String,
    #[belongs_to]
    pub author: Option<User>,
    #[has_many]
    pub comments: Vec<Comment>,
}
```

```rust
#[graphql::object]
impl Query {
    async fn posts(&self, #[graphql(default = 1)] page: u64) -> Result<Vec<Post>> {
        Ok(Post::query().latest().paginate(page, 20).await?.data)
    }

    async fn post(&self, id: i64) -> Result<Post> {
        Post::find(id).await
    }
}
```

- **Relations are loaded only when a client asks for them**, with one query for the
  whole list. 20 posts with their authors take 2 queries, not 21. The related
  models need `graphql` too.
- **Fields that JSON hides are hidden here too**, such as a password with
  `#[serde(skip_serializing, default)]`. All other columns are shown, so look
  through them first.

### More fields

Write `graphql(fields)` and add the methods next to the model:

```rust
#[model(graphql(fields))]
pub struct Post { /* ... */ }

#[graphql::fields]
impl Post {
    async fn excerpt(&self) -> String {
        self.body.limit(100)
    }
}
```

### Other types

`#[graphql::object]` also goes on a plain struct, and `#[graphql::choices]` on an enum:

```rust
#[graphql::object]
pub struct Stats {
    posts: i64,
    since: Date,
}

#[graphql::choices]
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Draft,
    Published,
}
```

## Changing data

Changes go in a second struct, the **mutation**. `#[graphql::input]` describes the
data a client sends:

```rust
#[graphql::input]
#[derive(Validate)]
pub struct NewPost {
    #[validate(required, max = 200)]
    pub title: String,
    pub body: String,
}

pub struct Mutation;

#[graphql::object]
impl Mutation {
    async fn create_post(&self, user: Auth<User>, input: NewPost) -> Result<Post> {
        user.posts().create(&input).await
    }
}
```

```rust
route.graphql("/graphql", GraphQL::new(Query).mutation(Mutation));
```

```graphql
mutation {
    createPost(input: { title: "Hello", body: "..." }) { id }
}
```

The [`#[validate]` rules](validation.md) are checked before your code runs.

## Who is asking

Arguments such as `user: Auth<User>` are read from the request, as in a handler, and
clients do not see them. This works for `Auth`, `Session`, `State`, `Db`, `Cookies`,
`Headers`, `Tenant` and the like, and with `Option<...>` around them. Put `#[request]`
before other [extractors](extractors.md). The method must return a `Result`.

```rust
async fn drafts(&self, user: Auth<User>) -> Result<Vec<Post>> {
    user.posts().where_("published", false).get().await
}
```

A visitor who is not logged in gets an `unauthorized` error for that field. To protect
everything, add a [guard](auth.md) to the route:

```rust
route.graphql("/graphql", api).middleware(require_auth());
```

Check [policies](authorization.md) as you would in a handler:
`user.authorize(PostPolicy::update, &post).await?`.

## Errors

Return the errors you know from handlers. The answer has their code:

```rust
async fn post(&self, id: i64) -> Result<Post> {
    Post::find(id).await
}
```

```json
{
    "data": null,
    "errors": [{
        "message": "Post 9 not found",
        "path": ["post"],
        "extensions": { "code": "not_found", "status": 404 }
    }]
}
```

GraphQL answers with the status `200` even then, so clients look at `errors`. Failed
validation has the messages for each field in `extensions.details`. In production the
text of server errors is hidden, as [everywhere else](error-handling.md).

## Subscriptions

A subscription sends new data as it happens, over a WebSocket. Its methods return a
stream:

```rust
use chyabrung::stream::{Stream, StreamExt};

pub struct Subscription;

#[graphql::subscription]
impl Subscription {
    async fn latest_post(&self) -> impl Stream<Item = Result<Post>> {
        live::changes("posts").then(|_| async { Post::query().latest().first_or_fail().await })
    }
}
```

`live::changes("posts")` gives a signal each time your code calls
`live::refresh("posts")`, for example after creating a post. With several servers, set
`LIVE_CONNECTION` as for [live updates](interactive.md#live-updates).

```rust
route.graphql("/graphql", GraphQL::new(Query).mutation(Mutation).subscription(Subscription));
```

Clients connect to the same address with the `graphql-transport-ws` protocol, which
Apollo, urql and the `graphql-ws` package speak.

## From a frontend

Send the query with `POST` as JSON. Any GraphQL client works, and so does `fetch`:

```js
const res = await fetch("/graphql", {
    method: "POST",
    headers: { "Content-Type": "application/json", "X-CSRF-Token": token },
    body: JSON.stringify({
        query: "query($id: Int!) { post(id: $id) { title } }",
        variables: { id: 1 },
    }),
});
const { data, errors } = await res.json();
```

The [CSRF token](auth.md#in-javascript) is needed when `csrf()` is on and the visitor
logs in with a session. For a frontend on another domain, allow it with
[`cors()`](middleware.md#cors), and for subscriptions with
`GraphQL::new(Query).allow_origin("https://app.example.com")`.

To upload a file, use a normal [upload route](storage.md).

## Limits

One query can ask for a lot, so there are limits:

| Method | What it does | Default |
|---|---|---|
| `.max_depth(10)` | how many levels a query may be nested | 15 |
| `.max_complexity(300)` | how many fields a query may name | 1000 |
| `.public()` | shows the `/graphql` page and the schema in production too | off |

Fields are counted once, not for every row. So limit your lists yourself, as with
`paginate`, and add a [rate limit](rate-limiting.md) to the route.

`GraphQL::new(Query).sdl()` gives the schema as text, for tools that make types from it.

## Tests

```rust
#[chyabrung::test]
async fn shows_a_post() {
    let client = TestClient::new(app());
    let query = json!({ "query": "{ post(id: 1) { title } }" });

    client.post("/graphql").json(&query).send().await
        .assert_ok()
        .assert_json_path("data.post.title", "Hello");
}
```

## More

This is built on [async-graphql](https://async-graphql.github.io/async-graphql/en/).
All of it is in `chyabrung::graphql::lib`, for things like interfaces and unions. Its
macros then need `#[graphql(crate = "::chyabrung::graphql::lib")]`.
