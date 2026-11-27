# The `chy` CLI

```sh
cargo install chyabrung-cli
chy --help
```

| command | description |
|---------|-------------|
| `chy new <app> [--template api\|blog\|saas] [--chyabrung-path DIR]` | scaffold an app (with `.env`, a fresh `APP_KEY`, tests) |
| `chy add <feature>... [--list]` | turn on framework features in `Cargo.toml` (e.g. `chy add ui auth sqlite`), adding `leptos` for `ui` and `chyabrung-testing` for `testing` |
| `chy dev [--features ..] [--reload-port 35729]` | build, run, watch `src/ app/ templates/ migrations/`, rebuild, restart and live-reload the browser; runs Tailwind in watch mode |
| `chy build [--static] [--no-wasm]` | minified CSS, WASM islands (`dist/pkg`), release binary; `--static` pre-renders to `dist/site` |
| `chy make:model Post [-m]` | `src/models/post.rs` (+ migration with `-m`) |
| `chy make:controller PostController` | CRUD handlers + `routes()` |
| `chy make:migration create_posts_table` | timestamped `.up.sql` / `.down.sql` (pre-filled for `create_*_table`) |
| `chy make:middleware EnsureAdmin` | middleware skeleton |
| `chy make:job SendWelcomeEmail` | job skeleton |
| `chy make:page blog/[slug]` | `app/blog/[slug]/page.rs` |
| `chy make:seeder users` | `database/seeds/users.sql` |
| `chy migrate` / `migrate:rollback [--step N]` / `migrate:status` / `migrate:fresh` | SQL migrations in `migrations/` |
| `chy db:seed` | `database/seeds/*.sql`, then `src/bin/seed.rs` if present |
| `chy key:generate [--show]` | write a random `APP_KEY` to `.env` |
| `chy deploy [--dry-run]` | one-command VPS deploy ([Deployment](deployment.md)) |

The database commands read `DATABASE_URL` (from `.env`) or `[database] url`
in `chyabrung.toml`. They support SQLite, PostgreSQL and MySQL.

Generators register new modules in the folder's `mod.rs` (for example
`src/models/mod.rs`). Add `mod models;` to your crate root once.

## Adding features

Instead of editing `Cargo.toml` by hand, enable framework features with `chy add`:

```sh
chy add ui              # adds the "ui" feature and leptos
chy add sqlite auth     # several at once
chy add testing         # chyabrung-testing as a dev-dependency
chy add --list          # everything you can add
```

Existing features and formatting are kept. The new crates download on your next build.

