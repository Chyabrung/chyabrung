# Passkeys

Users log in with a fingerprint, their face or the PIN of their device. There
is no password to forget, and a fake site cannot steal a passkey, because it
only works on the address it was made for.

## Add it to your app

```sh
chy make:passkeys
chy db:migrate
```

This needs the `auth` feature and a database. The command turns on the
`passkeys` feature, creates the migration and connects the routes. What else
you get depends on the app:

- **Apps with pages** (`views/`): `/settings/passkeys` adds and removes
  passkeys, and `/passkey` logs in with one.
- **API apps** (`src/controllers/`): a `PasskeyController`.

Users log in the way they do now, add a passkey on the settings page, and use
it from the next login on. When your `User` has `fn identity(&self) -> Identity`,
the login uses it. Otherwise the command says where to load your user.

> On your computer, open `http://localhost:2007` and not `http://127.0.0.1:2007`.
> Browsers do not make passkeys for an IP address.

## On a server

Set the address of your site in `.env`, exactly as visitors see it:

```sh
APP_URL=https://example.com
```

Passkeys need `https`. They belong to this address: `https://www.example.com`
is another one, so send visitors to one of the two. If you move to another
domain later, users have to add their passkeys again.

## A button on your own login page

`chy:passkey` on a form does the work in the browser. You write no JavaScript:

```html
<form method="post" action="/passkey" chy:passkey="/passkey/options">
    {{ csrf_field() }}
    <button>Log in with a passkey</button>
    <p>{{ error("credential") }}</p>
</form>
```

The browser gets the options from the address in `chy:passkey`, asks for the
fingerprint or face, and sends the form with its answer in the field
`credential`.

## Logging in

```rust
async fn options() -> Result<Json<JsonValue>> {
    Ok(Json(Passkey::challenge().await?))
}

async fn login(session: Session, input: LoginRequest) -> Result<Redirect> {
    let user: User = Passkey::user(&input.credential).await?;
    session.login(&user.identity())?;
    Ok(Redirect::to("/"))
}
```

`Passkey::user` checks the answer and loads the user. The login itself is up to
you, so an API can answer with [tokens](auth.md#login-for-mobile-apps) instead:
`tokens.login(&user.identity()).await?`.

You do not need a [two-factor](two-factor.md) code after a passkey. It already
is two factors: the device, and the finger, face or PIN of its owner.

## Adding a passkey

For a user who is logged in:

```rust
let options = Passkey::setup(user.id, &user.email).await?;               // JSON for the browser
Passkey::confirm(user.id, &input.name, &input.credential).await?;       // the name is for the list
```

| Method | What it does |
|---|---|
| `setup(user_id, account)` | options for adding a passkey; the device shows `account` next to it |
| `confirm(user_id, name, credential)` | saves the new passkey |
| `challenge()` | options for logging in |
| `user::<User>(credential)` | checks the answer and loads the user |
| `verify(credential)` | checks the answer and returns only the id; it does not look whether the account still exists |
| `list(user_id)` | the user's passkeys: `id`, `name`, `last_used_at`, `created_at` |
| `remove(user_id, id)` | removes one; `404` when it is not this user's |
| `remove_all(user_id)` | removes all, e.g. when you delete the account |

Something wrong with an answer is a normal validation error on the `credential`
field, so `{{ error("credential") }}` in a view shows it.

## With your own frontend

Without `browser.js`, use what browsers have built in:

```js
const options = await (await fetch("/api/passkey/options", { method: "POST" })).json();
const publicKey = PublicKeyCredential.parseRequestOptionsFromJSON(options.publicKey);
const credential = await navigator.credentials.get({ publicKey });
await fetch("/api/passkey/login", {
  method: "POST",
  headers: { "Content-Type": "application/json" },
  body: JSON.stringify({ credential }),
});
```

To add one, use `parseCreationOptionsFromJSON` and `navigator.credentials.create`.
`APP_URL` must be the address of the frontend, with its port.

## Security

- The server keeps only public keys. Nobody can log in with a copy of your database.
- The fingerprint or face never leaves the device.
- Every challenge works once and for five minutes.
- The routes for logging in are [rate limited](rate-limiting.md).
- Passkeys stay when a user changes the password. After a break-in, call `Passkey::remove_all`.
- Keep another way to log in, for users who lose their device.
