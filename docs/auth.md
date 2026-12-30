# Authentication and security

Enable the `auth` feature.

## Passwords (Argon2id)

```rust
let hash = password::hash("correct horse battery staple")?;      // PHC string
password::verify("correct horse battery staple", &hash);         // bool
let hash = password::hash_async(pw).await?;                      // off the async runtime
password::check_async(pw, user.map(|u| u.password_hash)).await;  // login check, see below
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

Options: `.cookie_name()`, `.ttl()`, `.anonymous_ttl()`, `.secure()`, `.same_site()`, `.domain(".example.com")`.

A session nobody is logged in to (one holding only a CSRF token or a cart)
lasts 2 hours from its last change (`.anonymous_ttl()`); a logged-in session
lasts `.ttl()`. `MemoryStore` keeps at most 100 000 sessions
(`MemoryStore::new(key).max_sessions(n)`). When it is full it drops sessions
of visitors who are not logged in first, so bots cannot use up memory or log
real users out.

## Logging in

```rust
async fn login(session: Session, input: LoginRequest) -> Result<Redirect> {
    let user: Option<User> = User::query().where_("email", input.email).first().await?;
    // `check_async` takes as long when the email is unknown as when the password
    // is wrong, so attackers can't time responses to find who has an account.
    if !password::check_async(input.password, user.as_ref().map(|u| u.password_hash.clone())).await {
        return Err(Error::unauthorized("Invalid credentials"));
    }
    let user = user.ok_or_else(|| Error::unauthorized("Invalid credentials"))?;
    session.login(&Identity::new(user.id.to_string()).with_name(user.name).with_role(user.role))?;  // regenerates the id
    Ok(Redirect::to("/dashboard"))
}

async fn logout(session: Session) -> Redirect { session.logout(); Redirect::to("/") }

async fn dashboard(user: Auth) -> String { format!("Hi {}", user.name.clone().unwrap_or_default()) }
```

`Auth` responds `401` when nobody is logged in. Use `Option<Auth>` for optional auth.
`Auth` holds the `Identity` saved at login; `Auth<User>` loads your `User`
model by its id, and responds `401` when that account is gone.

The roles and permissions in a session are the ones saved at login. To make
a role change or a deleted account count right away, reload the user in a
middleware on each request.

To also ask for a code from an authenticator app, see
[Two-factor authentication](two-factor.md).

To log in with a fingerprint or face instead of a password, see [Passkeys](passkeys.md).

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
`APP_KEY` is used, so tokens and session cookies never share a key. Leave
`JWT_SECRET` unset unless you need a separate secret.

For tokens that users make, name and revoke themselves, see [API tokens](api-tokens.md).

`.jwt_cookie("token")` also reads the token from a cookie. A missing,
expired or invalid cookie just leaves the visitor logged out, so public
pages and the login page keep working; an invalid `Bearer` header still
gets `401`.

## Guards, roles and permissions

```rust
let roles = Roles::new()
    .role("admin", &["*"])
    .role("editor", &["posts.*", "comments.moderate"]);

App::new()
    .state(roles)                                   // sessions() and authenticate() expand role permissions
    .middleware(authenticate().jwt(jwt))
    .routes(|route| {
        route.get("/account", AccountController::show).middleware(require_auth().redirect_to("/login"));
        route.prefix("/admin").middleware(require_role("admin")).group(|route| {
            route.get("/", AdminController::dashboard);
        });
        route.post("/posts/{id}", PostController::update).middleware(require_permission("posts.edit"));
    });

// or inline:
async fn publish(user: Auth, post: Post) -> Result<NoContent> {
    user.require_permission("posts.publish")?;      // 403 if missing
    Ok(NoContent)
}
```

Inside a handler, `user.has_permission("posts.edit")` answers with a `bool`.
For rules about one record ("only the author may edit this post"), write a
policy: see [Authorization](authorization.md).

Also available: `require_any_role(&[..])`, `require_login()` (refuses [API tokens](api-tokens.md)), `guard(|id| ...)` for custom
checks, and `guest_only("/dashboard")` for login pages. `.redirect_to(path)`
sends browsers to the login page instead of returning `401`.

## CSRF

```rust
App::new().middleware(sessions(key)).middleware(csrf().exempt("/webhooks"))
```

Unsafe requests (POST/PUT/PATCH/DELETE) must send the token from the
`chy_csrf` cookie, as a `_token` form field or an `X-CSRF-Token` header;
otherwise they get `419`. Add `sessions()` **before** `csrf()`: the token is
then kept in the session, so a `chy_csrf` cookie planted by another
subdomain is never trusted, and `session.login()` issues a fresh token. Multipart (file upload) forms can carry `_token`
as a field too. Requests with a `Bearer` token (APIs) are exempt (they don't
use the session login, only the token), and
`.exempt("/webhooks")` skips `/webhooks` and everything below it.
Read the token in handlers with the `CsrfToken` extractor (`token.field()`
renders the hidden input), in views with `{{ csrf_field() }}` (see [Views](views.md#forms)).
Requests from Rust scripts in views send the header automatically.

## OAuth (Google, GitHub)

```rust
let github = OAuth::github(&id, &secret, "https://app.example.com/auth/github/callback");
// or OAuth::from_env("github") with GITHUB_CLIENT_ID / GITHUB_CLIENT_SECRET / GITHUB_REDIRECT_URL

App::new().state(github).routes(|route| {
    route.get("/auth/github", |github: OAuth, s: Session| async move { github.redirect(&s) });
    route.get("/auth/github/callback", |github: OAuth, s: Session, Query(cb): Query<OAuthCallback>| async move {
        let user = github.callback(&s, &cb).await?;          // verifies state, exchanges code (PKCE), fetches profile
        s.login(&Identity::new(format!("github:{}", user.id)).with_name(user.name.unwrap_or_default()))?;
        Ok::<_, Error>(Redirect::to("/"))
    });
})
```

`OAuthUser` has `id`, `email`, `name`, `avatar` and the `raw` profile.
`email` is only set when the provider says the address is **verified**
(Google's `email_verified`, GitHub's primary verified address), so you can
safely match it to an existing account. Unverified addresses stay in `raw`.
Custom providers must send `email_verified: true` for `email` to be set.
`OAuth::custom(...)` supports any OAuth 2.0 provider.
