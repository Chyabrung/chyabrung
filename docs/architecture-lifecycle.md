# The life of a request

What happens between a click and the page? This is the way of every request:

```text
 request
    |
 1  server            reads the request
    |
 2  app middleware    first added runs first
    |
 3  maintenance       "back soon", after chy down
    |
 4  router            finds the route, or 404
    |
 5  route middleware  of the group, then of the route
    |
 6  arguments         Path, Post, Auth, your request type
    |
 7  handler           your function
    |
 8  response          a view, JSON, a redirect or an error
    |
    back through 5 and 2, the other way around
    |
 9  finish            error page, ETag, compression
    |
 answer
```

## When the app starts

Before the first request, `main.rs` runs once:

1. It reads `.env`. Variables that are already set win.
2. It connects to the database and runs new migrations.
3. It calls `app(..)`, which collects services, middleware and routes.
4. `app.serve()` puts it all together. Two routes with the same address, or a broken
   language file, stop the app here with a message, not later when a visitor comes.
5. The [schedule](scheduling.md) starts, if there is one, and the server listens on the port.

## 1. The server

It takes the connection and reads the headers. The body, such as an upload, is only read
when something asks for it. A client that is too slow, in sending or in
reading its answer, is cut off after 30 seconds.

`GET /_chy/health` is answered here, before everything else, so a
[health check](deployment.md#health-check) needs no login.

## 2. App middleware

Everything you added with `App::middleware`, in that order. It runs for every request, also
for files in `public/` and addresses that don't exist.

```rust
App::new()
    .middleware(request_id())     // first in, last out
    .middleware(logger())
    .middleware(sessions(key))    // last in, first out
```

Each one can change the request, pass it on with `next(req)`, and change the answer. Or it
answers by itself, and the rest never runs. See [Middleware](middleware.md).

The order matters: `csrf()` needs the session, so it comes after `sessions(key)`.

## 3. Maintenance

After `chy down`, visitors get a "back soon" page with status `503`. It comes after the
middleware, so these requests are still logged.

## 4. The router

It compares the address with your routes. All routes are put in a search tree at the start,
so an app with 1,000 routes finds one about as fast as an app with ten. When nothing fits:

| The address | Answer |
|---|---|
| does not exist | `404` |
| exists, but not for this method | `405`, with the methods that are allowed |
| has a `/` too many at the end | a redirect to the one without |

A `HEAD` request uses your `GET` route, without the body.

## 5. Route middleware

First that of the group, then that of the route itself. This is the place for
`require_auth()`: it stops a visitor before your handler, and before anything is loaded.

## 6. The arguments

Chyabrung makes the arguments of your handler, from left to right:

```rust
async fn update(user: Auth<User>, post: Post, input: PostRequest) -> Result<Redirect>
```

1. `user`: who is logged in? Nobody: `401`.
2. `post`: the row with the id in the address. Not there: `404`.
3. `input`: the form, checked. Not right: `422` with the errors, or back to the form.

The first one that fails gives the answer, and your function does not run. So inside it,
everything is there and valid. The argument that reads the body comes last, because a body
can be read only once. See [Requests and extractors](extractors.md).

## 7. Your handler

It runs as an async task. While it waits for the database, the same thread works for other
visitors. That is why slow calculations need [special care](concurrency.md#slow-calculations).

## 8. The response

Whatever you return is made into an answer: a `View`, `Json`, a model, a `Redirect` or a
text. With `?`, an error becomes one too, with the status that fits. If the code panics, the
visitor gets a `500` and the app keeps running.

The answer goes back through the middleware, the other way around.

## 9. The finish

- A failed page gets your own [error page](error-handling.md#your-own-error-pages). In
  development, a server error shows the details and the SQL that ran.
- The answer gets a version (`ETag`). A browser that already has it receives only `304`.
- Texts are compressed.

See [Performance](performance.md#what-happens-by-itself).

## When the app stops

On Ctrl-C, or when a new version is deployed, the app takes no new connections and finishes
the requests it has, for up to 30 seconds. See
[Graceful shutdown](deployment.md#graceful-shutdown).

## See it yourself

```sh
chy routes                        # every route with its middleware, in order
RUST_LOG=chyabrung=debug chy dev  # what happens while it runs
```
