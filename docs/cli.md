# The `chy` CLI

```sh
cargo install --path crates/cli
chy --help
```

| command | description |
|---------|-------------|
| `chy new <app> [--template api\|blog\|saas] [--chyabrung-path DIR]` | scaffold an app (with `.env`, a fresh `APP_KEY`, tests) |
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
