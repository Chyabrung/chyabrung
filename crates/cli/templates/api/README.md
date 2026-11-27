# {{app_name}}

A JSON API built with [Chyabrung](https://github.com/Chyabrung/chyabrung) 🥁.

## Run it

```sh
chy dev          # http://127.0.0.1:2007, rebuilds and restarts on every save
cargo test       # run the tests in tests/
chy build        # optimized release build
```

## Where things go

```
{{app_name}}/
├── src/
│   ├── main.rs              starts the app (rarely edited)
│   ├── lib.rs               wires everything together: state, middleware, routes
│   ├── routes.rs            ★ every URL of the app: start here
│   ├── controllers/         handlers that answer requests, one file per feature
│   │   ├── auth_controller.rs     register, login, me
│   │   ├── post_controller.rs     index, store, show, update, destroy
│   │   ├── stats_controller.rs
│   │   ├── upload_controller.rs
│   │   └── realtime_controller.rs Server-Sent Events and WebSocket
│   ├── models/              one struct per database table (User, Post)
│   ├── requests/            incoming data and its validation rules
│   └── middleware/          code that runs before/after handlers (empty at first)
├── migrations/              SQL that creates and changes tables
├── database/seeds/          sample data for development
├── public/                  static files, served at /assets/...
├── storage/public/          user uploads (created automatically, not in git)
├── tests/                   automated tests
├── .env                     secrets and local settings (not in git)
└── chyabrung.toml           app settings: name, port, database, deploy
```

Every folder explains itself: open its `mod.rs` or `README.md`.

## How a request flows

```
browser / client
   │  GET /api/posts/1
   ▼
routes.rs           finds the handler for this URL
   ▼
middleware          logging, CORS, auth... (src/lib.rs)
   ▼
requests/           checks the input (422 with messages if invalid)
   ▼
controllers/        post_controller::show
   ▼
models/             Post::find(&db, 1)  →  database
   ▼
JSON response
```

## Adding a feature: comments

```sh
chy make:model Comment -m              # src/models/comment.rs + a migration
chy make:controller CommentController  # src/controllers/comment_controller.rs
chy migrate                            # create the table
```

1. Edit the migration in `migrations/` to add your columns, and the fields in `src/models/comment.rs`.
2. Add a `CommentRequest` with validation rules in `src/requests/`.
3. Connect the URLs in `src/routes.rs`, e.g. `.get("/comments", comment_controller::index)`.
4. Add a test in `tests/`.

## Endpoints

| Method | URL | What it does |
|---|---|---|
| `POST` | `/api/auth/register` | create an account, returns a token |
| `POST` | `/api/auth/login` | log in, returns a token |
| `GET` | `/api/me` | the logged-in user (send `Authorization: Bearer <token>`) |
| `GET` | `/api/posts` | published posts (`?page=1&per_page=10`) |
| `POST` | `/api/posts` | create a post (logged in) |
| `GET` | `/api/posts/:id` | one post |
| `PUT` | `/api/posts/:id` | edit your post |
| `DELETE` | `/api/posts/:id` | delete your post |
| `GET` | `/api/stats` | counts, cached for a minute |
| `POST` | `/api/upload` | upload a file (logged in, multipart) |
| `GET` | `/api/events` | live events (Server-Sent Events) |
| `GET` | `/ws` | WebSocket echo |
