# Performance

Every app is fast without setup: responses are compressed, browsers keep what
they already have, and `chy dev` tells you when a page asks the database too
much.

## What happens by itself

| What | How |
|------|-----|
| Compression | text, JSON, JavaScript, SVG and WebAssembly from 860 bytes, with Brotli or gzip |
| Unchanged pages | `GET` responses get an `ETag`; a browser that has the page receives an empty `304` |
| Files | links to stylesheets, scripts and images in views get a version, so browsers keep the file for a year and still load a new one at once |
| Small files | up to 64 KB are served from memory, and read again after they change |
| `chy build` | compresses `public/` and the Rust scripts once, as small as possible, into `dist/compressed/` |

You write `<link rel="stylesheet" href="/assets/app.css">`, and the page has
`/assets/app.css?v=1f0c52a9b7d3e846`. When the file changes, so does the
address. Fonts and files named inside a stylesheet keep their plain address
and are cached for an hour.

A page with an `ETag` is sent with `Cache-Control: private, no-cache`: only
the visitor's own browser keeps it, and it asks the server every time. The
handler still runs; what is saved is sending the page again. To skip the work
too, keep results in the [cache](cache.md).

### Turning it off

For one response, set its `Cache-Control` header:

```rust
([("cache-control", "no-transform")], body)     // not compressed
([("cache-control", "no-store")], body)         // no ETag, never kept
```

For the whole app:

```rust
App::new()
    .without_compression()      // a proxy in front of the app compresses
    .without_etags()
```

## Slow and repeated queries

This page runs one query for the posts and one more for every author:

```rust
let posts = Post::query().get().await?;
for post in &posts {
    let author = post.author().first().await?;
}
```

Open it under `chy dev` and the terminal says so, with your line and the fix:

```text
WARN GET /posts: the same query on `users` ran 50 times, once per row
  sql: SELECT * FROM "users" WHERE "users"."id" = ? LIMIT 1
  at:  src/controllers/post_controller.rs:14
  fix: load `author` together with the list: Post::with(&["author"]), then read `.author`
```

[Loading relations](relationships.md#loading-relations) shows what else you can load with a list:
only some rows, the newest few of each, and totals.

It also reports the same query with the same values, rows inserted one by
one, queries slower than 200 ms and lists of 1000 rows or more. Each query is
reported once. Nothing is recorded in production.

### In tests

```rust
c.get("/posts").send().await
    .assert_ok()
    .assert_no_repeated_queries()
    .assert_max_queries(3);
```

A query for every row shows from 5 rows on, so create at least that many.
`.queries()` returns the SQL of the request.

## chy optimize

```sh
chy optimize
```

Reads your source and lists what could be better. It changes nothing.

- **Queries** in `for` loops, and what `chy dev` noticed since the last rebuild
- **Indexes** missing on the columns your relations search
- **Handlers** in `src/controllers/` without a route
- **Dependencies** and `chyabrung` features the app does not use
- **Files**: large pictures in `public/`

It reads code without running it, so treat the list as advice: a crate that
only a macro uses can be reported although it is needed. It cannot know
whether visitors ever open a route.
