# API tokens

Users make a token for each script or app that acts for them, give it a name,
and revoke it when they no longer need it. Revoking works at once, unlike a
[JWT](auth.md#jwt), which stays valid until it expires.

## Add it to your app

```sh
chy make:api-tokens
chy db:migrate
```

This needs the `auth` feature and a database. Apps with pages get
`/settings/api-tokens`; apps with only controllers get an `ApiTokenController`.
The command prints the lines it could not add itself.

Your app accepts the tokens with one line. The function turns your user into an
`Identity`, the same one you use at login:

```rust
App::new().middleware(authenticate().jwt(jwt).api_tokens(User::identity))
```

Without JWTs, leave out `.jwt(jwt)`. Clients send the token as a header:

```sh
curl -H "Authorization: Bearer chy_..." https://example.com/api/me
```

`user: Auth`, `Auth<User>`, guards and policies work as they do after a login.
The user is loaded for each request, so a changed role or a deleted account
counts right away.

## Making and revoking

```rust
let new = ApiToken::create(user.id, "My laptop").await?;
new.token                                        // "chy_...": show it now, it cannot be read again

ApiToken::create(user.id, "Backups")
    .permissions(["posts.read"])
    .expires_in(90.days())
    .await?;
```

| Method | What it does |
|---|---|
| `ApiToken::create(user_id, name)` | makes a token |
| `ApiToken::list(user_id)` | the user's tokens: `id`, `name`, `permissions`, `last_used_at`, `expires_at`, `created_at` |
| `ApiToken::revoke(user_id, id)` | revokes one; `404` when it is not this user's |
| `ApiToken::revoke_all(user_id)` | revokes all, e.g. after a password change |

## Permissions

A token without `permissions` may do everything its owner may. A limited token
passes `require_permission("posts.read")` and `user.has_permission("posts.read")`
only when the token **and** its owner have the permission. `posts.*` works too.

A limited token has no roles, so `require_role("admin")` refuses it. Two checks
do not look at the token's permissions: `require_auth()`, and
[policies](authorization.md), which only see your `User`. Add
`require_permission(...)` to the routes that a limited token must not reach.

`require_login()` refuses every API token. Use it for routes that change the
account, such as the ones that make tokens; the generated routes have it.

In a handler, `user.token` is `Some` when the request came with an API token.

## Security

- Only a hash of each token is stored.
- An unknown or revoked token gets `401` with the code `invalid_token`, an
  expired one `token_expired`.
- Every token starts with `chy_`, so tools that look for leaked secrets can find it.
