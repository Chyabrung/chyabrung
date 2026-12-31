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

A browser sends your cookies with a request, even when the request comes from
another website. So a bad website could hide a form that posts to your app, and
your app would think the logged-in user sent it. This is called cross-site
request forgery (CSRF).

`csrf()` stops this. Each visitor gets a secret token, and every `POST`, `PUT`,
`PATCH` and `DELETE` must send it back. Other websites can't read the token, so
their requests get a `419`.

```rust
App::new()
    .middleware(sessions(key))
    .middleware(csrf())
```

New apps have this already. Keep `sessions()` **before** `csrf()`: the token is
then kept in the session, and logging in makes a new one.

`GET` requests are not checked, so a `GET` route should never change anything.

### In a form

Put `csrf_field()` in every form that is not a `GET`:

```html
<form method="post" action="/posts">
    {{ csrf_field() }}
    <input name="title">
    <button>Publish</button>
</form>
```

It adds a hidden `_token` field. In a form that uploads files, keep it above the
file inputs.

### In JavaScript

These send the token for you: `api` in [React components](react.md#save-and-load-data),
requests from [Rust scripts](views.md#calling-your-api) and [live pages](live.md).

With your own `fetch`, put the token in the page and send it as a header:

```html
<meta name="csrf-token" content="{{ csrf_token() }}">
```

```js
const token = document.querySelector('meta[name="csrf-token"]').content;

await fetch("/posts", {
    method: "POST",
    headers: { "Content-Type": "application/json", "X-CSRF-Token": token },
    body: JSON.stringify({ title: "Hello" }),
});
```

The token is also in the `chy_csrf` cookie, which JavaScript can read.

### In a handler

```rust
async fn form(token: CsrfToken) -> Html<String> {
    Html(format!("<form method=\"post\">{}<button>Save</button></form>", token.field()))
}
```

### Routes without the check

Some requests come from other servers, such as a payment service calling your
webhook. They have no token, so leave those paths out:

```rust
csrf().exempt("/webhooks").exempt("/api/login")
```

This covers `/webhooks` and everything below it. Check such requests in another
way, such as the signature the service sends.

Requests with an `Authorization: Bearer` token are not checked either. Browsers
never add that header on their own, and the session login is ignored for them.

### When you get a `419`

- **The form has no token**: add `{{ csrf_field() }}` inside the `<form>`.
- **Your `fetch` fails**: send the `X-CSRF-Token` header.
- **The page was open for a long time**: the session ended, and the token with
  it. Reload the page. For visitors who are not logged in this takes 2 hours;
  change it with `.anonymous_ttl()` on [`sessions`](#sessions).
- **The user logged in from another tab**: that makes a new token. Reload the page.
- **It only fails on a server without `https`**: outside local development the
  cookies are only sent over `https`.
- **Another server calls the route**: use `.exempt(..)`, or a Bearer token.

### In tests

Open a page first, so the client has a token, then send it with `.csrf()`:

```rust
client.get("/posts/create").send().await.assert_ok();
client.post("/posts").csrf().form(&json!({ "title": "Hello" })).send().await;
```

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
