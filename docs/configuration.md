# Configuration, errors and logging

## Environments

`APP_ENV` (or `CHY_ENV`) selects the environment: `development` (default),
`testing`, `production`, or any custom name such as `staging`.

| | development | production |
|---|---|---|
| 5xx error messages | shown | replaced by a generic text |
| HTML error pages | detailed (status, message, cause chain, hints) | minimal |
| logs | compact, human-readable | JSON lines |
| session/CSRF cookies | not `Secure` | `Secure` |

## `.env` files

`App::new()` loads `.env.<APP_ENV>` and `.env`. Variables already set in the
process environment always win.

```dotenv
APP_ENV=development
APP_KEY=base64:...            # chy key:generate
DATABASE_URL=sqlite://app.db
REDIS_URL=redis://127.0.0.1:6379
RUST_LOG=info,chyabrung::sql=debug
```

## `chyabrung.toml`

```toml
[app]
name = "shop"
port = 3000

[database]
url = "${DATABASE_URL:-sqlite://shop.db}"

[mail]
from = "Shop <hello@shop.test>"

[environments.production.app]
port = 8080
```

```rust
let cfg = Config::load()?;
let port: u16 = cfg.get_or("app.port", 3000);
let from: String = cfg.require("mail.from")?;      // helpful error if missing
#[derive(Deserialize)] struct Mail { from: String }
let mail: Mail = cfg.section("mail")?;
App::new().config(cfg);                             // then State<Config> in handlers
```

Lookup order for `cfg.get("database.url")`:
1. the environment variable `DATABASE_URL`,
2. `[environments.<env>.database] url`,
3. `[database] url`.

`${VAR}` and `${VAR:-default}` are expanded in strings.

## Errors

Return `Result<T>` (that is, `Result<T, chyabrung::Error>`) from handlers.
`?` converts any `std::error::Error` into a 500. Use the constructors for
specific statuses:

```rust
Err(Error::not_found("No such order"))
Err(Error::forbidden("Only owners can do that"))
Err(Error::unprocessable("Coupon expired").with_code("coupon_expired"))
Err(Error::bad_request("Invalid").with_details(json!({"field": "sku"})))
```

Every error renders as:

```json
{"error": {"status": 404, "code": "not_found", "message": "No such order"}}
```

Validation errors include `details.fields`. Browsers (`Accept: text/html`)
get an HTML page instead: a detailed one in development, a minimal one in
production.

Database errors map automatically: missing rows → 404, unique violations →
409, pool timeouts → 503.

## Logging and tracing

Chyabrung uses [`tracing`](https://docs.rs/tracing). `App::new()` installs a
subscriber filtered by `RUST_LOG` (default `info`):

```rust
tracing::info!(order_id = 42, "order shipped");
```

- `logger()` emits one event per request inside an `http` span with method,
  path and request id.
- SQL statements are logged at `debug` level under `chyabrung::sql`.
- In production, logs are JSON lines, ready for Loki, Datadog or CloudWatch.

To use your own subscriber (e.g. OpenTelemetry), install it before `App::new()`.
Chyabrung only installs one if none is set.
