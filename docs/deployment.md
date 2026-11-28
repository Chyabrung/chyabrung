# Deployment

## One command: `chy deploy`

Requirements: an Ubuntu/Debian VPS reachable over SSH with key-based auth,
and `ssh`/`scp` on your machine. For HTTPS, point your domain's A/AAAA
records at the server first.

```toml
# chyabrung.toml
[deploy]
host = "203.0.113.10"
user = "root"                    # default
domain = "shop.example.com"      # enables Nginx + Let's Encrypt
email = "you@example.com"        # for Let's Encrypt
port = 8000                      # app port behind Nginx
path = "/opt/shop"               # default /opt/<app>
build = "remote"                 # "local" (cargo build here) or "remote" (build on the server)
target = "x86_64-unknown-linux-gnu"   # optional cross target for local builds
env_file = ".env.production"     # uploaded as <path>/.env
```

```sh
chy deploy --dry-run    # prints the systemd unit, the Nginx site and the remote script
chy deploy
```

What it does:

1. **Build**: `cargo build --release` locally (optionally cross-compiled), or
   upload the sources and build on the server (installs Rust if needed).
2. **Upload** the binary, `public/`, `dist/`, `migrations/`, `chyabrung.toml`
   and the env file.
3. **systemd**: creates a system user named after the app and installs
   `/etc/systemd/system/<app>.service`, which runs the app as that user (never
   as root) with `APP_ENV=production`, `APP_HOST=127.0.0.1`, `APP_PORT=<port>`,
   `Restart=always`, a graceful `SIGTERM` stop, `NoNewPrivileges`,
   `PrivateTmp`, `ProtectSystem=full` and `ProtectHome`; then enables and
   restarts it. The app may write its own folder (SQLite, `storage/`), but its
   binary stays owned by root, and `.env` is readable only by root and the
   app (`640`). Files are staged in `~/.chy-staging/<app>` of the SSH user,
   never in the shared `/tmp`.
4. **Nginx**: installs a reverse-proxy site (keepalive upstream, WebSocket
   upgrade headers, `X-Forwarded-*`, unbuffered streaming for SSE and
   streamed pages, long-cached `/assets/` and `/pkg/`), runs `nginx -t` and reloads.
5. **TLS**: `certbot --nginx -d <domain> --redirect` the first time.

Building on Windows: local builds produce Windows binaries. Use `build = "remote"`,
or set `target` with a Linux cross linker (e.g. `cargo zigbuild`).

Re-running `chy deploy` performs a zero-config update. In-flight requests
finish thanks to graceful shutdown (30 s by default, `App::shutdown_timeout`).
Run migrations at startup (as the templates do) or over SSH with `chy migrate`.

## Containers

```dockerfile
FROM rust:1 AS build
WORKDIR /app
COPY . .
RUN cargo build --release

FROM debian:stable-slim
WORKDIR /app
COPY --from=build /app/target/release/shop /app/shop
COPY public ./public
COPY migrations ./migrations
ENV APP_ENV=production APP_HOST=0.0.0.0 APP_PORT=8000
EXPOSE 8000
CMD ["/app/shop"]
```

## Production checklist

- `APP_ENV=production`, plus a strong `APP_KEY` (`chy key:generate`). JWTs use a key derived from it; set `JWT_SECRET` only for a separate secret.
- `secure_headers().hsts(31_536_000)` once HTTPS works.
- `rate_limit(...).trust_proxy(true)` behind Nginx, with `proxy_set_header X-Real-IP $remote_addr;` so clients can't fake their IP.
- Use PostgreSQL or MySQL for multi-instance deployments; SQLite is fine on a single server.
- Logs are JSON in production. Ship stdout with journald, Vector or Fluent Bit.
