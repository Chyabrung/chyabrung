# Authentication and security

Enable the `auth` feature.

## A login API in one command

```sh
chy make:auth
chy db:migrate
```

This adds the routes below, the three emails, and a test for all of it. It uses the `User` model
and the table `users` of a new app, and makes them in an app that has none. The code is in your app, so change what you like. There are no pages: how your login
looks is up to you, in [views](views.md), [React](react.md) or an app of its own.

| Route | Send | Does |
|---|---|---|
| `POST /api/auth/register` | `name`, `email`, `password`, `password_confirmation` | makes the account, and sends the email to confirm the address |
| `POST /api/auth/login` | `email`, `password`, `remember` | logs in, once the address is confirmed |
| `GET /api/auth/me` | | the logged-in user |
| `POST /api/auth/logout` | | logs out |
| `GET /api/auth/devices` | | [where the user is logged in](#a-list-of-devices) |
| `DELETE /api/auth/devices/{id}` | | logs out one of them |
| `POST /api/auth/token` | `email`, `password` | logs in an app: answers with [tokens](#login-for-mobile-apps) instead of a cookie |
| `POST /api/auth/token/refresh` | `refresh_token` | the next tokens |
| `POST /api/auth/token/logout` | `refresh_token` | logs out that app |
| `POST /api/auth/logout-others` | `password` | logs out every other device |
| `POST /api/auth/change-password` | `current_password`, `password`, `password_confirmation` | changes the password, and logs out every other device |
| `POST /api/auth/forgot-password` | `email` | sends a link to choose a new password |
| `POST /api/auth/reset-password` | `id`, `token`, `password`, `password_confirmation` | saves the new password, and logs out every device |
| `GET /api/auth/verify-email/{id}/{token}` | | the link in the email: confirms the address |
| `POST /api/auth/resend-verification` | `email` | sends that email again |

A `POST` from a browser also needs the [CSRF token](#in-javascript). The three `token` routes do not:
they use no cookies.

### The page for a new password

The email links to `/reset-password?id=7&token=...` on your site. Make a page there with a
form for the new password, and send it with the `id` and `token` from the address to
`POST /api/auth/reset-password`. To use another address, change `forgot_password` in
`src/controllers/auth_controller.rs`.

A link works once, for one hour.

### Who has an account stays private

`register`, `forgot-password` and `resend-verification` answer the same whether the email has
an account or not. Somebody who registers twice gets an email that says so. That is why
`register` does not log in, and why `login` gives the same answer for a wrong password and for
an email that is not confirmed yet. Show that message as it is, with a button for
`resend-verification`.

### Guessing passwords

One address may try 10 times a minute, and one email 30 times an hour, from wherever the tries
come. The right password or a new one starts the count again. While the [cache](cache.md),
which has the counts, cannot be reached, nobody can log in.

### When a user changes their email

Empty `email_verified_at` when your app saves a new address, and send the email again. The user
stays logged in. Routes that need a confirmed address can ask for it:

```rust
use crate::middleware::verified;

route.post("/orders", store).middleware(verified);     // 403 `email_not_verified` until then
```

### Sending the emails

While you develop, emails show in the terminal. For real ones, fill in the `MAIL_*`
[settings](mail.md), and set `APP_URL` to the address of your site: the links start with it.

For a code from an authenticator app, run `chy make:two-factor` next. It adds itself to this
login.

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
under ~4 KB.

> **Logging out and cookie sessions.** With the default cookie store nothing
> is kept on the server, so `logout()` clears the cookie in that browser but
> cannot stop a copy someone else already has: it stays valid until the
> session `ttl` (7 days by default) runs out. If your users log in, keep the sessions in the
> database.

### Sessions in the database

New apps keep them there. For an app that is older:

```sh
chy make:migration create_sessions_table
chy db:migrate
```

```rust
App::new().state(db).middleware(database_sessions(key))      // instead of `sessions(key)`
```

Now a session ends when you say so, also for a stolen cookie. `chy make:auth` sets this up for
you. Everybody who is logged in when you switch has to log in again.

The cookie holds only an id, and the table only a hash of it. A row is written when somebody
logs in. The small session of a visitor who is not logged in stays in the signed cookie, so
bots do not fill your table. Expired rows are deleted while the app runs.

`SessionMiddleware::new(MemoryStore::new(key))` keeps the sessions in memory instead: for one
server, and gone after a restart. For another place, implement `SessionStore`.

```rust
async fn cart(session: Session) -> Result<String> {
    let mut items: Vec<String> = session.get("cart").unwrap_or_default();
    items.push("drum".into());
    session.insert("cart", &items)?;
    session.flash("notice", "Added to cart")?;          // available on the next request only
    Ok(format!("{} items", items.len()))
}
```

Options: `.cookie_name()`, `.ttl()`, `.remember_ttl()`, `.anonymous_ttl()`, `.secure()`, `.same_site()`, `.domain(".example.com")`.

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

### Remember me

```rust
session.remember(input.remember)?;       // a `bool`, from a checkbox
session.login(&user.identity())?;
```

| | The login lasts |
|---|---|
| `remember(true)` | 30 days (`.remember_ttl()`) |
| `remember(false)` | until the browser closes, and 7 days at most |
| not called | 7 days (`.ttl()`) |

### Log out other devices

These need [sessions in the database](#sessions-in-the-database):

```rust
session.logout_others().await?;          // everywhere except here
session.logout_user(user.id).await?;     // everywhere, for example after a password reset
```

Ask for the password first, with the rule [`current_password`](validation.md#passwords).
Apps that logged in with [`Tokens`](#login-for-mobile-apps) are logged out too, when their access
token expires. [API tokens](api-tokens.md) and a JWT you made with `jwt.issue` stay valid.

### A list of devices

Show users where they are logged in, and let them end a login they don't know. This needs
[sessions in the database](#sessions-in-the-database) too:

```rust
async fn devices(session: Session) -> Result<Json<Vec<Device>>> {       // chyabrung::auth::Device
    Ok(Json(session.devices().await?))
}

async fn logout_device(session: Session, Path(id): Path<String>) -> Result<NoContent> {
    session.logout_device(&id).await?;       // 404 when it is not one of theirs
    Ok(NoContent)
}
```

| A `Device` has | |
|---|---|
| `id` | for `logout_device`; nobody can log in with it |
| `name` | like `Chrome on Windows`, from the `User-Agent` header. A client can send any name, so don't decide anything by it |
| `ip` | the address it logged in from. Behind a proxy, set `TRUST_PROXY` |
| `logged_in_at`, `last_active_at` | the second one to the minute; for an app with tokens, its last refresh |
| `current` | `true` for the device that asks, which is first in the list |

### Links in emails

`key.token` makes a token for a link, without a table to keep it in:

```rust
let about = [&user.id.to_string(), &user.email];
let token = key.token("change-email", &about.map(|s| s.as_str()), 1.hour());
let url = absolute_url(&format!("/change-email/{}/{token}", user.id))?;

// later, when somebody opens the link:
if key.token_is_valid("change-email", &about.map(|s| s.as_str()), &token) { /* ... */ }
```

The token is only valid for the same purpose and the same values, until the time is up. Put
a value in it that changes when it is used, such as the old password hash, and it works once.
`absolute_url` starts with `APP_URL`.

### Who is logged in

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

A JWT cannot be ended before it expires. For a login, use the `Tokens` below.

### Login for mobile apps

An app without cookies logs in with two tokens: an *access token* that works for some minutes,
and a *refresh token* that gets the next pair. `chy make:auth` sets this up. By hand:

```rust
let jwt = Jwt::with_key(key.derive("jwt")).ttl(15.minutes());

App::new()
    .state(jwt.clone())
    .middleware(database_sessions(key))                // the logins are kept there
    .middleware(authenticate().jwt(jwt))
    .middleware(csrf().exempt("/api/auth/token"))      // these routes use no cookies
```

```rust
async fn token(tokens: Tokens, input: LoginRequest) -> Result<Json<TokenPair>> {
    let user = check_login(input).await?;              // your password check
    Ok(Json(tokens.login(&user.identity()).await?))
}

async fn refresh_token(tokens: Tokens, input: RefreshTokenRequest) -> Result<Json<TokenPair>> {
    Ok(Json(tokens.refresh(&input.refresh_token, User::identity).await?))
}

async fn logout_token(tokens: Tokens, input: RefreshTokenRequest) -> Result<NoContent> {
    tokens.logout(&input.refresh_token).await?;
    Ok(NoContent)
}
```

The answer is `{"access_token": "...", "refresh_token": "chyr_...", "token_type": "Bearer", "expires_in": 900}`.
In the app:

1. Keep both tokens in the safe storage of the phone.
2. Send `Authorization: Bearer <access_token>` with each request.
3. On a `401` with the code `token_expired`, refresh, **save both new tokens**, and send the
   request again.
4. On a `401` with the code `login_ended`, show the login.

Each refresh token works once. When an old one comes back, somebody has a copy of it, and the
login ends for both. Only for 30 seconds may the app send the last one again, in case the answer
was lost; it gets the same new token.

A refresh loads the user again, so a changed role counts from then on, and a deleted account is
logged out. An app that does not refresh for 30 days is logged out (`jwt.refresh_ttl(...)`).

These logins are in the [list of devices](#a-list-of-devices), and `logout_others` and
`logout_user` end them. An access token that is already out works until it expires, so keep its
time short.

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

The token is also in the `chy_csrf` cookie, which JavaScript can read. It looks different there,
and on every page, so that nobody can guess it from the size of compressed pages. All forms of it
work.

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
