# Configuration and logging

## Environments

`APP_ENV` (or `CHY_ENV`) selects the environment: `development`, `testing`,
`production`, or any custom name such as `staging`. Without it, debug builds
(`cargo run`, `chy dev`) run as `development` and release builds
(`cargo build --release`) as `production`, so a server started without
settings never shows development error pages.

| | development / testing | production, staging and other names |
|---|---|---|
| 5xx error messages | shown | replaced by a generic text |
| [HTML error pages](error-handling.md#what-visitors-get) | detailed (status, message, cause chain, hints) | minimal |
| logs | compact, human-readable | JSON lines (production) |
| session/CSRF cookies | not `Secure` | `Secure` |
| missing `APP_KEY` | random key, with a warning | error |
| `/docs` and `/openapi.json` | served | off (see `OpenApi::public`) |

`APP_KEY` must be at least 32 bytes; `chy key:generate` makes one.

## `.env` files

`App::new()` loads `.env.<APP_ENV>` and `.env`. Variables already set in the
process environment always win.

New projects get two files with the same settings:

- `.env`: this machine's settings, with a freshly generated `APP_KEY`. It is
  in `.gitignore`; never commit it.
- `.env.example`: the same list with an empty `APP_KEY`, committed so others
  know which settings exist. After cloning, run `cp .env.example .env` and
  `chy key:generate`.

The `.env` looks like this:

```dotenv
APP_NAME="shop"
APP_ENV=development
APP_KEY=base64:...            # chy key:generate
APP_HOST=127.0.0.1
APP_PORT=2007
APP_URL=                        # https://shop.example.com, for full file URLs and passkeys

DB_CONNECTION=pgsql
DB_HOST=127.0.0.1
DB_PORT=5432
DB_DATABASE=shop
DB_USERNAME=postgres
DB_PASSWORD=

MAIL_MAILER=log
MAIL_SCHEME=null
MAIL_HOST=127.0.0.1
MAIL_PORT=2525
MAIL_USERNAME=null
MAIL_PASSWORD=null
MAIL_FROM_ADDRESS="hello@example.com"
MAIL_FROM_NAME="${APP_NAME}"

FILESYSTEM_DISK=local
AWS_ACCESS_KEY_ID=
AWS_SECRET_ACCESS_KEY=
AWS_DEFAULT_REGION=auto
AWS_BUCKET=
AWS_ENDPOINT=
AWS_URL=
AWS_PREFIX=
AWS_USE_PATH_STYLE_ENDPOINT=true

RUST_LOG=info
```

Empty values and `null` count as unset, and `${VAR}` refers to another variable.

Settings you add when you need them:

| Setting | Does |
|---|---|
| `APP_LOCALE`, `APP_FALLBACK_LOCALE` | the default language, and the one for missing texts ([Localization](localization.md)) |
| `MESSAGES_URL` | where messages between [services](services.md) travel, such as `redis://127.0.0.1:6379` |
| `MQTT_URL` | the [MQTT](mqtt.md) broker of your devices, such as `mqtt://127.0.0.1:1883` |
| `LIVE_CONNECTION` | `redis` or `pgsql`: live updates reach the visitors of every server ([Live updates](interactive.md#several-servers)) |

### Largest request

A request may be 2 MB. A larger one gets a `413` answer. Uploads often need more, so change it
where you build your app:

```rust
App::new().body_limit(20 * 1024 * 1024)      // 20 MB for a whole request
```

A server in front of your app has its own limit. For Nginx it is 1 MB, unless you set
`client_max_body_size 20m;`. To limit one kind of file, use a
[rule for that field](validation.md#files). Large files can go
[straight to storage](storage.md), without passing through your app.

### Behind a proxy

Behind Nginx, Caddy or a load balancer, every request seems to come from the proxy. Then all
visitors share one [rate limit](rate-limiting.md). Say which header holds the real address:

```dotenv
TRUST_PROXY=x-real-ip
```

| Setting | Use it when |
|---|---|
| `x-real-ip` | your proxy always sets it. Nginx: `proxy_set_header X-Real-IP $remote_addr;` |
| `x-forwarded-for` | your proxy adds the address at the end of this header. Nginx: `proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;` |

`chy deploy` sets it for you. Leave it out when visitors reach your app directly: anybody can
send these headers, and would get around your limits.

### Database settings

The app, `chy db:migrate` and the other commands find the database the same way
(first match wins):

1. `DATABASE_URL`, a full URL such as `postgres://user:pass@host:5432/shop`
   (Docker and most hosting providers set this);
2. `DB_CONNECTION` with the `DB_*` settings:

   | `DB_CONNECTION` | Uses | Defaults |
   |---|---|---|
   | `pgsql` (or `postgres`) | `DB_HOST`, `DB_PORT`, `DB_DATABASE`, `DB_USERNAME`, `DB_PASSWORD` | `127.0.0.1`, `5432` |
   | `mysql` (or `mariadb`) | the same | `127.0.0.1`, `3306` |
   | `sqlite` | `DB_DATABASE`: the file | `database/database.sqlite` (the folder is created) |

   Passwords with special characters need no escaping. Without `DB_CONNECTION` it is `pgsql`.

New apps use PostgreSQL. In development, the app creates the database
`DB_DATABASE` when your local PostgreSQL server does not have it yet, so
`DB_USERNAME` and `DB_PASSWORD` are all you fill in. In production, create it yourself.

For a database without a server, run `chy add sqlite` and set `DB_CONNECTION=sqlite`
without the other `DB_*` settings.

To use MySQL, enable the driver with `chy add mysql`, then set:

```dotenv
DB_CONNECTION=mysql
DB_HOST=127.0.0.1
DB_PORT=3306
DB_DATABASE=shop
DB_USERNAME=root
DB_PASSWORD=secret
```

## `chyabrung.toml`

```toml
[app]
name = "shop"
port = 2007

[mail]
from = "Shop <hello@shop.test>"

[environments.production.app]
port = 8080
```

```rust
let cfg = Config::load()?;
let port: u16 = cfg.get_or("app.port", 2007);
let from: String = cfg.require("mail.from")?;      // helpful error if missing
#[derive(Deserialize)] struct Mail { from: String }
let mail: Mail = cfg.section("mail")?;
App::new().config(cfg);                             // then State<Config> in handlers
```

Lookup order for `cfg.get("app.port")`:
1. the environment variable `APP_PORT` (dots become underscores, upper-cased),
2. `[environments.<env>.app] port`,
3. `[app] port`.

`${VAR}` and `${VAR:-default}` are expanded in strings.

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
  `spans` lists the spans a line is in, such as `http` with the request id.
- While the server runs, lines are written together every few milliseconds, so
  requests do not wait for them. Errors are written at once.

To use your own subscriber (e.g. OpenTelemetry), install it before `App::new()`.
Chyabrung only installs one if none is set.
