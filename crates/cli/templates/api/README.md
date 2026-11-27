# {{app_name}}

A JSON API built with [Chyabrung](https://github.com/Chyabrung/chyabrung) 🥁.

```sh
chy dev          # run with hot reload on http://127.0.0.1:3000
cargo test       # run the API tests
chy build        # optimized release build
```

Endpoints: `POST /api/auth/register`, `POST /api/auth/login`, `GET /api/me`,
`GET|POST /api/posts`, `GET|PUT|DELETE /api/posts/:id`, `GET /api/stats`,
`POST /api/upload`, `GET /api/events` (SSE) and `GET /ws` (WebSocket).

Migrations are defined in Rust (`src/lib.rs`) and run at startup. Add SQL
migrations with `chy make:migration create_comments_table` and run them with `chy migrate`.
