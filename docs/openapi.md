# API docs (OpenAPI / Swagger)

Chyabrung generates an [OpenAPI 3.1](https://spec.openapis.org/oas/v3.1.0) spec
from your routes and serves it with Swagger UI, so frontend and mobile
developers get up-to-date docs without extra work.

```rust
App::new()
    .routes(|route| {
        route.resource("/posts", PostController);
    })
    .openapi(OpenApi::new("Blog API", env!("CARGO_PKG_VERSION")));
```

- `GET /docs`: Swagger UI (try requests from the browser, with a token).
- `GET /openapi.json`: the spec, for code generators and API clients.

The spec is built once, when the app starts, from every route registered by then.

## What gets documented

Every route appears with its method, path and path parameters. Methods of a
[`#[controller]`](routing.md#controllers) are documented from the handler itself:

| In the handler | In the spec |
|---|---|
| doc comment | summary (first line) and description (the rest) |
| request type (`input: PostRequest`) | the request body (`POST`, `PUT`, `PATCH`) or query parameters (`GET`), and a `422` response |
| model (`post: Post`) | its path parameter, typed like the primary key |
| `Json<T>` / `Form<T>` / `Multipart` argument | request body |
| `Query<T>` | one query parameter per field |
| `Path<i64>`, `Path<(String, i64)>` | typed path parameters |
| `user: Auth`, `user: Auth<User>` | bearer-token security and a `401` response |
| `-> Post`, `-> Vec<Post>`, `-> Page<Post>`, `-> Json<T>` (or a `Result` of one) | the `200` response body |
| `-> Created<T>` | a `201` response with that body |
| `-> NoContent` | a `204` response |
| `-> StatusCode` on a `DELETE` | a `204` response |
| `{id}` in the path | a `404` response |
| `{page?}` in the path | both addresses, with and without it |
| `.where_number("id")`, `.where_in(...)` | what the parameter allows |
| `.deprecated("2027-01-01")` | marked as deprecated |
| controller name | the tag (section): `PostController` → `Post` |

```rust
/// Create a post.
///
/// The author is the logged-in user.
async fn store(user: Auth, input: PostRequest) -> Result<Created<Post>> { ... }
```

## Schemas

Types describe themselves with the `ToSchema` trait:

- `#[derive(Validate)]` request types implement it, and their rules become
  constraints: `min`/`max` → `minLength`/`maxLength` (or `minimum`/`maximum`,
  `minItems`/`maxItems`), `email` → `format: email`, `url` → `format: uri`,
  `regex` → `pattern`.
- `#[model]` models implement it (`#[model(no_schema)]` turns that off).
- Other types: `#[derive(ToSchema)]`. Unit-only enums become string enums.
  Don't add it next to `Validate` or `Model`, which already provide it.
- Doc comments become descriptions. `#[serde(rename, rename_all, skip, default)]`
  are respected, and `#[serde(skip_serializing)]` fields (like a password hash)
  are hidden from response schemas.
- A type without a schema shows up as "any JSON". Nothing fails to compile.

```rust
#[derive(Serialize, ToSchema)]
pub struct TokenResponse {
    /// Send as `Authorization: Bearer <token>`.
    pub token: String,
    pub user: User,
}
```

## Hand-written routes

Closures and plain functions can be described with `.doc(...)`:

```rust
route.get("/health", || async { "ok" }).doc(|d| d.summary("Health check").tag("System"));
route.post("/import", import).doc(|d| d.json_body(|c| ImportRequest::schema(c)).auth());
route.get("/internal", internal).doc(|d| d.hidden()); // leave it out of the spec
```

Static files and `/docs` itself are never listed.

## Options

```rust
OpenApi::new("Blog API", "1.0.0")
    .description("Markdown shown at the top of the docs.")
    .server("https://api.example.com")
    .docs_path("/api/docs")          // default /docs
    .spec_path("/api/openapi.json")  // default /openapi.json
```

`app.openapi_spec(&config)` returns the spec as JSON without serving it, for
example to write it to a file in CI.

The spec and the docs page are served in development and testing only: they
list every route of your API. To publish them in production too, use
`OpenApi::new(..).public(true)`.

The docs page loads one exact version of Swagger UI from the jsDelivr CDN with
integrity hashes, so the browser refuses the files if the CDN ever serves
something else. If you set a Content-Security-Policy, allow
`cdn.jsdelivr.net` for `/docs`.
