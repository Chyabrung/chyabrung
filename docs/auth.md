# Authentication and security

Enable the `auth` feature.

## Passwords (Argon2id)

```rust
let hash = password::hash("correct horse battery staple")?;      // PHC string
password::verify("correct horse battery staple", &hash);         // bool
let hash = password::hash_async(pw).await?;                      // off the async runtime
```

## Sessions

```rust
App::new().middleware(sessions(Key::from_env()?))   // APP_KEY; `chy key:generate`
```

The default store keeps data in a signed cookie, which is stateless and
works with many instances. Data is signed, not encrypted, and must stay
under ~4 KB. For server-side data use `SessionMiddleware::new(MemoryStore::new(key))`,
or implement `SessionStore` (e.g. on Redis).

> **Logging out and cookie sessions.** With the default cookie store nothing
> is kept on the server, so `logout()` clears the cookie in that browser but
> cannot revoke a copy someone else already has: it stays valid until the
> session `ttl` (7 days by default) runs out. If you need "log out
> everywhere" or instant revocation, use a server-side store, or set a
> shorter `.ttl()`.

```rust
async fn cart(session: Session) -> Result<String> {
    let mut items: Vec<String> = session.get("cart").unwrap_or_default();
    items.push("drum".into());
    session.insert("cart", &items)?;
    session.flash("notice", "Added to cart")?;          // available on the next request only
    Ok(format!("{} items", items.len()))
}
```

Options: `.cookie_name()`, `.ttl()`, `.secure()`, `.same_site()`, `.domain(".example.com")`.

## Logging in

```rust
async fn login(State(db): State<Db>, session: Session, Form(f): Form<Login>) -> Result<Redirect> {
    let user: User = User::query(&db).where_("email", f.email).first_or_fail().await?;
    if !password::verify(&f.password, &user.password_hash) {
        return Err(Error::unauthorized("Invalid credentials"));
    }
    session.login(&Identity::new(user.id.to_string()).with_name(user.name).with_role(user.role))?;  // regenerates the id
    Ok(Redirect::to("/dashboard"))
}

async fn logout(session: Session) -> Redirect { session.logout(); Redirect::to("/") }

async fn dashboard(Auth(user): Auth) -> String { format!("Hi {}", user.name.unwrap_or_default()) }
```

`Auth` responds `401` when nobody is logged in. Use `Option<Auth>` for optional auth.

## JWT

```rust
let jwt = Jwt::from_env()?.ttl(Duration::from_secs(3600)).issuer("my-api");   // JWT_SECRET or APP_KEY
let token = jwt.issue(&Identity::new("42").with_role("admin"))?;

App::new()
    .state(jwt.clone())
    .middleware(authenticate().jwt(jwt))       // Authorization: Bearer <token> → Identity
```

Tokens are HS256. `alg` is pinned, signatures are compared in constant
time, and `exp`/`nbf`/`iss` are checked with 30 s leeway. Every token must
have an `exp` claim (`issue` always adds one). Expired tokens return `401`
with code `token_expired`. Without `JWT_SECRET`, a key derived from
`APP_KEY` is used, so tokens and session cookies never share a key.

## Guards, roles and permissions

```rust
let roles = Roles::new()
    .role("admin", &["*"])
    .role("editor", &["posts.*", "comments.moderate"]);

App::new()
    .state(roles)                                   // authenticate() expands role permissions
    .middleware(authenticate().jwt(jwt))
    .group("/account", |r| r.middleware(require_auth().redirect_to("/login")).get("/", account))
    .group("/admin", |r| r.middleware(require_role("admin")).get("/", admin))
    .group("/posts", |r| r.middleware(require_permission("posts.edit")).post("/:id", edit));

// or inline:
async fn publish(Auth(u): Auth) -> Result<StatusCode> {
    u.authorize("posts.publish")?;                  // 403 if missing
    Ok(StatusCode::NO_CONTENT)
}
```

Also available: `require_any_role(&[..])`, `guard(|id| ...)` for custom
checks, and `guest_only("/dashboard")` for login pages. `.redirect_to(path)`
sends browsers to the login page instead of returning `401`.

## CSRF

```rust
App::new().middleware(sessions(key)).middleware(csrf().exempt("/webhooks"))
```

Unsafe requests (POST/PUT/PATCH/DELETE) must send the token from the
`chy_csrf` cookie, as a `_token` form field or an `X-CSRF-Token` header;
otherwise they get `419`. Multipart (file upload) forms can carry `_token`
as a field too. Requests with a `Bearer` token (APIs) are exempt, and
`.exempt("/webhooks")` skips `/webhooks` and everything below it.
Read the token in handlers with the `CsrfToken` extractor (`token.field()`
renders the hidden input), or in pages with `cx.extension::<CsrfToken>()`.
Server functions called from islands send the header automatically. Server
functions also only accept `Content-Type: application/json`, which browsers
cannot send cross-site without a CORS preflight.

## OAuth (Google, GitHub)

```rust
let github = OAuth::github(&id, &secret, "https://app.example.com/auth/github/callback");
// or OAuth::from_env("github") with GITHUB_CLIENT_ID / GITHUB_CLIENT_SECRET / GITHUB_REDIRECT_URL

App::new()
    .state(github)
    .get("/auth/github", |State(gh): State<OAuth>, s: Session| async move { gh.redirect(&s) })
    .get("/auth/github/callback", |State(gh): State<OAuth>, s: Session, Query(cb): Query<OAuthCallback>| async move {
        let user = gh.callback(&s, &cb).await?;          // verifies state, exchanges code (PKCE), fetches profile
        s.login(&Identity::new(format!("github:{}", user.id)).with_name(user.name.unwrap_or_default()))?;
        Ok::<_, Error>(Redirect::to("/"))
    })
```

`OAuthUser` has `id`, `email`, `name`, `avatar` and the `raw` profile.
`OAuth::custom(...)` supports any OAuth 2.0 provider.
