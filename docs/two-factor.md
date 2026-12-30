# Two-factor authentication

Users confirm their login with a 6-digit code from an authenticator app
(Google Authenticator, Microsoft Authenticator, 1Password and others). They
also get recovery codes for when they lose their phone.

## Add it to your app

```sh
chy make:two-factor
chy db:migrate
```

This needs the `auth` feature and a database. It creates the migration and
connects the routes. What else you get depends on the app:

- **Apps with pages** (`views/`): `/settings/two-factor` turns it on and off, and
  `/two-factor` asks for the code at login. The command shows the lines to
  add to your login handler.
- **API apps** (`src/controllers/`): a `TwoFactorController`, and `login`
  takes an optional `code`.

## Logging in with sessions

After the password check, ask whether a code is needed:

```rust
if TwoFactor::challenge(&session, &identity).await? {
    return Ok(Redirect::to("/two-factor"));
}
session.login(&identity)?;
```

When `challenge` returns `true` the user is not logged in yet. The
`/two-factor` form finishes the login, within 10 minutes:

```rust
TwoFactor::login(&session, &input.code).await?;
```

Do this in every place that calls `session.login` after a password.

## Logging in to an API

```rust
TwoFactor::check(user.id, input.code.as_deref()).await?;
```

It passes when the user has two-factor off or the code is right. Without a
code the answer is `401` with the error code `two_factor_required`, so the
client can ask for the code and send the login again with it.

## Turning it on and off

```rust
let setup = TwoFactor::setup(user.id, &user.email).await?;             // setup.qr goes in <img src=...>
let recovery_codes = TwoFactor::confirm(user.id, &input.code).await?;  // show them once
TwoFactor::disable(user.id, &input.code).await?;
```

| Method | What it does |
|---|---|
| `setup(id, account)` | QR code, secret and link for the authenticator app |
| `confirm(id, code)` | turns it on and returns 8 recovery codes |
| `enabled(id)` | whether it is on |
| `disable(id, code)` | turns it off; needs a code |
| `new_recovery_codes(id, code)` | replaces the recovery codes |
| `reset(id)` | turns it off **without** a code, for an admin helping a locked-out user |

A wrong code is a normal validation error on the `code` field, so
`{{ error("code") }}` in a view shows it. Recovery codes work everywhere a code does.

## Security

- Secrets are encrypted with `APP_KEY`. If you change `APP_KEY`, users with
  two-factor on have to be `reset`.
- Recovery codes are stored only as hashes.
- Every code works once.
- After five wrong codes, the user's two-factor check is locked for five minutes.
- The name shown in the authenticator app is `APP_NAME`.

## Testing

`totp::code` gives the code an authenticator app would show:

```rust
use chyabrung::auth::totp;

let code = totp::code(&setup.secret)?;
travel(31.seconds());    // a code works once, so move on to the next one
```
