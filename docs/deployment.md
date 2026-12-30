# Deployment

```sh
chy deploy                        # the target in chyabrung.toml, or docker
chy deploy --target docker        # containers on this machine, or an image for a registry
chy deploy --target vps           # your own server: systemd, Nginx, HTTPS
chy deploy --target aws           # Amazon ECS: load balancer, HTTPS, auto scaling
chy deploy --target cloudflare    # Cloudflare Containers behind a Worker

chy deploy --dry-run              # show the commands and files, change nothing
chy deploy:releases               # list the releases you can go back to
chy deploy:rollback               # go back to the one before
```

Every target does the same things in the same order:

1. **Check the settings** in `.env.production`. Nothing is deployed while
   something in it cannot work.
2. **Build for production**: optimized across crates (`lto`, one codegen
   unit), without debug symbols, with minified CSS and compiled Rust scripts.
   A `[profile.release]` in your `Cargo.toml` replaces these settings.
3. **Run the new migrations**, once, with the new version.
4. **Start the new version** next to the old one and wait for its
   [health check](#health-check). (Docker on this machine replaces the
   container instead, so it is away for a moment.)
5. **Switch visitors over**, then stop the old version once its requests are
   done. If the new version is not healthy, the old one stays or comes back.

Each deploy is a *release* named after its time, such as `20261229101500`.
The last five are kept.

To choose the target once, put it in `chyabrung.toml`:

```toml
[deploy]
target = "vps"
env_file = ".env.production"     # default
keep = 5                         # releases kept for a rollback
```

## Production settings

The first deploy creates `.env.production` from your `.env.example`, with a
new `APP_KEY`, and adds it to `.gitignore`. Fill in your mail server, API keys
and so on, and keep a copy in a password manager: without the `APP_KEY`,
users are logged out and encrypted values are lost.

`chy deploy` stops when:

- `APP_ENV` is not `production`, or `APP_KEY` is missing or too short;
- the database can't work: a driver the app is built without, an SQLite file
  on a target that wipes its disk (AWS, Cloudflare), or `localhost` where
  that means the container itself.

It warns when a setting of `.env.example` is missing, when emails only go to
the log, and when uploads or the cache are on a disk that is wiped.
`APP_HOST` and `APP_PORT` are set by the target.

## Docker

Needs [Docker](https://docs.docker.com/get-docker/) with Compose 2.24 or newer.

```sh
chy deploy --target docker
```

Writes the `Dockerfile`, `.dockerignore` and `docker-compose.yml` if they are
missing (as [`chy docker`](cli.md#docker) does), builds the image, and starts
it with the services your app uses: PostgreSQL with the `postgres` feature,
Redis with the `redis` feature, otherwise an SQLite file in a volume. Set
`DATABASE_URL` (or `DB_HOST`) to use a database elsewhere. Then open <http://localhost:8000>
(`PORT` in `.env.production` changes the port).

To build an image for Kubernetes or another host, name a registry you are
logged in to. The image is pushed instead of started:

```toml
[deploy.docker]
registry = "ghcr.io/me/shop"
```

## Your own server

Needs an Ubuntu or Debian server you can reach with an SSH key. For HTTPS,
first point your domain at it.

```toml
[deploy.vps]
host = "203.0.113.10"
domain = "shop.example.com"      # HTTPS needs the domain
email = "you@example.com"        # for Let's Encrypt
```

```sh
chy deploy --target vps
```

| Setting | Default | |
|---|---|---|
| `user` | `root` | or a user who can run `sudo` without a password |
| `path` | `/opt/<app>` | |
| `port` | `8000` | the app uses this port and the next one, behind Nginx |
| `build` | `remote` | `local` compiles on your computer instead |
| `triple` | | cross-compile target of local builds, e.g. `x86_64-unknown-linux-gnu` |

The first deploy installs what is missing (Nginx, Certbot, Rust, a C
compiler). The app runs as its own system user, never as root, and can write
only `storage/` and `database/`, which are shared by all releases. Files
written anywhere else are gone after the next deploy.

The new version starts on the second port, and Nginx switches when it is
healthy, so no visitor sees an error. Both versions run for a moment, so
migrations should not break the old one (see [Migrations](#migrations)).

Look at the logs with `journalctl -u 'shop@*' -f` on the server.

Without an `.env.production` on your computer, the server keeps the settings
it has.

## AWS

Needs Docker and the [AWS command line tool](https://aws.amazon.com/cli/),
logged in, and a PostgreSQL or MySQL database the app can reach (for example
Amazon RDS).

```sh
chy deploy --target aws
```

This uses Amazon ECS Express Mode. The first deploy creates an ECR repository,
two IAM roles, a log group and the service, and AWS adds the load balancer
and an HTTPS address. **These cost money while they exist.** Your settings are
stored encrypted in SSM Parameter Store under `/chyabrung/<app>/`.

```toml
[deploy.aws]                     # everything is optional
region = "eu-west-1"             # default: the region of the `aws` tool
cpu = "256"                      # 1024 is one CPU
memory = "512"                   # MB
min = 1                          # instances
max = 3
subnets = ["subnet-..."]         # default: the default network
security_groups = ["sg-..."]
task_role = "arn:aws:iam::...:role/shop"   # what the app may use, e.g. S3
```

`cpu`, `memory`, `min`, `max`, the network and the role apply when the service
is created. Migrations run as a separate task in the same network as the app.
The disk is wiped on every deploy: keep uploads on [S3](storage.md).

To remove everything: `aws ecs delete-express-gateway-service`, then delete
the ECR repository, the parameters and the roles.

## Cloudflare

Needs Docker, [Node.js](https://nodejs.org), a Cloudflare plan with
Containers (`npx wrangler login` once), and a database that is reachable from
the internet.

```sh
chy deploy --target cloudflare
```

```toml
[deploy.cloudflare]              # everything is optional
domain = "shop.example.com"      # default: a workers.dev address
instance = "basic"               # lite, basic, standard-1 to standard-4
instances = 1
sleep_after = 10                 # minutes without a request
account_id = "..."               # needed with several accounts
```

The first deploy writes `deploy/cloudflare/worker.js`, which starts the
container and passes requests on, and `wrangler.json`, which remembers the
releases. Commit both; you may edit them. Settings are uploaded as encrypted
Worker secrets.

- A container sleeps when nobody visits, and the next visitor waits while it
  starts. Background jobs and schedules stop too, so run those elsewhere.
- Migrations run in Docker on your computer.
- The disk is wiped on every start: keep uploads on S3 or R2.

## Health check

Every app answers `GET /_chy/health`:

```json
{ "status": "ok", "checks": { "database": "ok" } }
```

The status is `200` when all checks pass and `503` when one fails. The
database from `Db::connect_env()` is checked without any setup. Add your own
checks for what the app cannot work without:

```rust
async fn search() -> Result<()> {
    client::get("http://search:7700/health").send().await?;
    Ok(())
}

App::new().health_check("search", search)
```

A check that takes more than 3 seconds has failed, and results are reused for
a second. Reasons go to the log, never into the response. The health check is
answered before middleware and during `chy down`. On AWS, the load balancer
also uses it while the app runs and replaces instances that fail it, so don't
add checks for things the app can do without.

## Migrations

A deploy runs pending migrations before the new version starts. If one fails,
the deploy stops and the old version stays live.

The old version keeps running while the database already has the new tables.
Add columns and tables first, and drop old ones in a later deploy, when no
running version uses them.

## Rollback

```sh
chy deploy:rollback                         # the release before the live one
chy deploy:rollback --to 20261229101500
chy deploy:rollback --migrations 1          # also undo the last batch of migrations
```

A rollback starts the older release, waits until it is healthy, and removes
the release it replaces, so the next rollback never lands on it. The database
is left alone unless you pass `--migrations`: one batch is what one deploy
migrated. Undoing a migration can delete data.

With `[deploy.docker] registry`, start an older tag where the image runs.

## Graceful shutdown

On `SIGTERM` or Ctrl-C the app takes no new connections and finishes the
requests it has, for up to 30 seconds (`App::shutdown_timeout`). Your server
and Docker wait 35 seconds before they force it to stop. Job workers finish
the jobs they are running when `main` waits for them:

```rust
let worker = tokio::spawn(worker(queue).run_until(chyabrung::shutdown_signal()));
app.serve().await;
let _ = worker.await;
```

## Production checklist

- `secure_headers().hsts(31_536_000)` once HTTPS works.
- `TRUST_PROXY` tells rate limits where to find a visitor's address. `chy deploy`
  sets it for the `vps`, `cloudflare` and `aws` targets. Behind a proxy of your
  own, set it to the header that proxy always writes: `x-real-ip` or
  `x-forwarded-for`. Leave it out when visitors reach the app directly, or they
  can fake their address.
- JWTs use a key derived from `APP_KEY`; set `JWT_SECRET` only for a separate secret.
- Use PostgreSQL or MySQL with more than one instance; SQLite is fine on a single server.
- Logs are JSON in production, on standard output.
