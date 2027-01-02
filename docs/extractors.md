# Requests and extractors

Handler arguments are extractors. All but the last implement
`FromRequestParts`; the last may consume the body (`FromRequest`).

| extractor | gives you | failure |
|-----------|-----------|---------|
| `Path<T>` | typed path params | 400 |
| `Query<T>` | typed query string; blank values are `None` | 400 |
| `Json<T>` | JSON body (`Content-Type: application/json`) | 415 / 400 (syntax) / 422 (shape) / 413 |
| `Form<T>` | URL-encoded body (or query for GET); blank values are `None`, a ticked checkbox is `true` | 415 / 422 |
| `Multipart` | `multipart/form-data` fields and files | 400 / 413 |
| `State<T>` | app state from `App::state(value)` | 500 (not registered) |
| `Extension<T>` | values inserted by middleware | 500 |
| `Headers` / `HeaderMap` | request headers | — |
| `Cookies` | request cookies | — |
| `Method`, `Uri`, `MatchedPath`, `ConnectInfo` | request metadata | — |
| `UrlFor` | URL generation for named routes | — |
| `ApiVersion` | the [version of the API](routing.md#api-versions) | 500 (not in a version) |
| `String`, `Bytes`, `Body`, `Request` | raw body / request | 413 |
| a `#[derive(Validate)]` type, e.g. `input: PostRequest` | the request input (query for `GET`, JSON or form body otherwise), validated; may hold an `UploadedFile` | 422 |
| a `#[model]` type, e.g. `post: Post` | the row named by `{post}` or `{id}` in the URL | 404 |
| `Db`, `Jwt`, `Mailer`, `Queue`, `OAuth` | the one registered with `.state(...)` | 500 |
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

Put an `UploadedFile` in an input type. The form is sent as
`multipart/form-data`:

```rust
#[derive(Deserialize, Validate)]
struct NewPost {
    #[validate(required)]
    title: String,
    #[validate(image, max_kilobytes = 2048)]
    cover: Option<UploadedFile>,
    #[serde(default)]
    photos: Vec<UploadedFile>,
}

async fn store(input: NewPost) -> Result<Redirect> {
    if let Some(cover) = &input.cover {
        cover.store("covers").disk("public").await?;     // needs the `storage` feature
    }
    Ok(Redirect::to("/posts"))
}
```

| Method | Gives you |
|---|---|
| `size()`, `bytes()` | the size in bytes, the contents |
| `extension()`, `mime_type()`, `is_image()` | what the file is, told by its contents |
| `client_name()`, `client_mime_type()` | what the visitor's browser says; don't trust it |

See [File storage](storage.md#file-uploads) for saving files. The whole form is
held in memory and must fit in the body limit. For large files, take `Multipart`
and stream them:

```rust
async fn upload(mut form: Multipart) -> Result<String> {
    while let Some(field) = form.next_field().await? {
        if field.file_name().is_some() {
            storage::write_stream("videos/1.mp4", field).await?;
            return Ok("saved".into());
        }
        let _text = field.text().await?;          // a normal form field
    }
    Err(Error::bad_request("no file"))
}
```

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
struct Device(String);

impl FromRequestParts for Device {
    async fn from_request_parts(parts: &mut http::request::Parts) -> Result<Self> {
        let id = parts.headers.get("x-device-id").and_then(|v| v.to_str().ok());
        id.map(|id| Device(id.to_string())).ok_or_else(|| Error::bad_request("send X-Device-Id"))
    }
}
```
