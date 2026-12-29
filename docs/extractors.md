# Requests and extractors

Handler arguments are extractors. All but the last implement
`FromRequestParts`; the last may consume the body (`FromRequest`).

| extractor | gives you | failure |
|-----------|-----------|---------|
| `Path<T>` | typed path params | 400 |
| `Query<T>` | typed query string | 400 |
| `Json<T>` | JSON body (`Content-Type: application/json`) | 415 / 400 (syntax) / 422 (shape) / 413 |
| `Form<T>` | URL-encoded body (or query for GET) | 415 / 422 |
| `Multipart` | `multipart/form-data` fields and files | 400 / 413 |
| `State<T>` | app state from `App::state(value)` | 500 (not registered) |
| `Extension<T>` | values inserted by middleware | 500 |
| `Headers` / `HeaderMap` | request headers | — |
| `Cookies` | request cookies | — |
| `Method`, `Uri`, `MatchedPath`, `ConnectInfo` | request metadata | — |
| `UrlFor` | URL generation for named routes | — |
| `String`, `Bytes`, `Body`, `Request` | raw body / request | 413 |
| a `#[derive(Validate)]` type, e.g. `input: PostRequest` | the request input (query for `GET`, JSON or form body otherwise), validated | 422 |
| a `#[model]` type, e.g. `post: Post` | the row named by `{post}` or `{id}` in the URL | 404 |
| `Db`, `Jwt`, `Storage`, `Mailer`, `Queue`, `OAuth` | the one registered with `.state(...)` | 500 |
| `Option<T>` | `None` instead of an error | — |
| `Result<T>` | the error, to handle yourself | — |
| `Auth<User>` (auth, db) | the logged-in user as your model | 401 |
| `Auth`, `Session`, `CsrfToken` (auth) | identity, session, CSRF token | 401 / 500 |
| `Tenant`, `TenantDb` (tenancy) | current tenant, scoped DB | 404 |
| `WebSocketUpgrade` | WebSocket handshake | 400 |

```rust
#[derive(Deserialize)]
struct Search { q: String, page: Option<u32> }

async fn search(db: Db, headers: Headers, Query(s): Query<Search>) -> Result<Json<Vec<Post>>> {
    let ua = headers.get("user-agent").unwrap_or("?");
    tracing::info!(%ua, "search");
    Ok(Json(Post::query().where_like("title", format!("%{}%", s.q)).get().await?))
}
```

## Body limits

Buffering extractors read at most 2 MiB by default; larger bodies get `413`.
Change it with `App::body_limit(10 * 1024 * 1024)`.

## File uploads

```rust
async fn upload(mut form: Multipart) -> Result<String> {
    while let Some(field) = form.next_field().await? {
        if field.file_name().is_some() {
            // Random file name, original (sanitized) extension, streamed to disk:
            let path = field.save_to_dir("storage/uploads").await?;
            return Ok(path.display().to_string());
        }
        let _text = field.text().await?;          // a normal form field
    }
    Err(Error::bad_request("no file"))
}
```

Or store it on S3/R2 with [`Storage`](storage.md): `storage.put(key, field.bytes().await?)`.

## Cookies

```rust
async fn prefs(cookies: Cookies) -> (Cookie, String) {
    let theme = cookies.get("theme").unwrap_or("light").to_string();
    (Cookie::new("seen", "1").http_only(true).max_age(Duration::from_secs(86400)), theme)
}
```

`Cookie::removal("name")` deletes a cookie. Signed, server-verified data
belongs in the [session](auth.md).

## Writing your own extractor

```rust
struct ApiVersion(u8);

impl FromRequestParts for ApiVersion {
    async fn from_request_parts(parts: &mut http::request::Parts) -> Result<Self> {
        let v = parts.headers.get("x-api-version").and_then(|v| v.to_str().ok()).unwrap_or("1");
        v.parse().map(ApiVersion).map_err(|_| Error::bad_request("bad X-Api-Version"))
    }
}
```
