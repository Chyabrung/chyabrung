# Architecture overview

A Chyabrung app is one Rust program. It answers requests, makes the pages, talks to the
database and runs background work, all in one process. There is no second server to start
and no separate frontend to connect, unless you want one.

You can build an app without reading this section. Read it when you want to know what
happens behind your code.

## The big picture

```text
 browser, phone, other service
              |
              v
 +-------------------------- your app ---------------------------+
 |                                                               |
 |  server --> middleware --> router --> handler --> response    |
 |                                          |                    |
 |                  models, cache, mail, jobs, storage, views    |
 |                                          |                    |
 +------------------------------------------|--------------------+
                                            v
                  PostgreSQL, Redis, S3, a mail server ...
```

| Part | Does | Your code |
|---|---|---|
| Server | takes connections, speaks HTTP/1 and HTTP/2 | none |
| Middleware | runs before and after every request: logging, sessions | `.middleware(..)` in `src/lib.rs` |
| Router | finds the function for an address | `src/routes/` |
| Handler | does the work | an `async fn` |
| Services | the database, cache, mail ... | `.state(..)` in `src/lib.rs` |
| Views | make the HTML | `views/` |

## Four ideas

**One place where everything comes together.** The function `app` in `src/lib.rs` lists
what your app has: its services, middleware and routes. To understand an app, start there.

**Ask for what you need.** A handler has arguments, and Chyabrung fills them in. Write
`post: Post` and you get the post of the address, or the visitor gets a `404`:

```rust
async fn show(post: Post) -> View {
    view("posts.show", data! { post })
}
```

**Mistakes show early.** The Rust compiler checks your handlers. The app checks its routes
when it starts, and `chy check` checks your views.

**The same app everywhere.** `chy dev`, production and your [tests](testing.md) all use the
function `app`. A test calls it directly, without a server.

## The crates

Your app uses one library, `chyabrung`. It is made of smaller ones, called crates. The
[Cargo features](features.md#cargo-features) you turn on decide which are included. These are the main ones:

```text
                        your app
                           |
                       chyabrung                    one name for everything
                           |
     +------+------+-------+-------+----------+------+
     |      |      |       |       |          |      |
     db    auth   jobs    mail   storage   services  ws
     |      |      |       |       |          |      |
     +------+------+-------+-------+----------+------+
                           |
                     chyabrung-core                 server, router, views
                           |
                      Hyper, Tokio                  HTTP, async Rust
```

| Crate | Has |
|---|---|
| [`chyabrung`](https://crates.io/crates/chyabrung) | everything below under one name, and `prelude` with what you use most |
| [`chyabrung-core`](https://crates.io/crates/chyabrung-core) | server, router, extractors, middleware, views, live pages, validation, settings, HTTP client |
| [`chyabrung-ws`](https://crates.io/crates/chyabrung-ws) | WebSockets |
| [`chyabrung-graphql`](https://crates.io/crates/chyabrung-graphql) | GraphQL APIs |
| [`chyabrung-notifications`](https://crates.io/crates/chyabrung-notifications) | notifications, by email, on your site and through your own channels |
| [`chyabrung-macros`](https://crates.io/crates/chyabrung-macros) | `#[model]`, `#[controller]`, `#[live]`, `#[derive(Validate)]` |
| [`chyabrung-db`](https://crates.io/crates/chyabrung-db) | connections, query builder, models, migrations, cache |
| [`chyabrung-auth`](https://crates.io/crates/chyabrung-auth) | sessions, JWT, passwords, policies, CSRF, OAuth |
| [`chyabrung-jobs`](https://crates.io/crates/chyabrung-jobs) | background jobs |
| [`chyabrung-mail`](https://crates.io/crates/chyabrung-mail) | emails |
| [`chyabrung-storage`](https://crates.io/crates/chyabrung-storage) | files on disk, S3 and R2 |
| [`chyabrung-services`](https://crates.io/crates/chyabrung-services) | messages between apps |
| [`chyabrung-grpc`](https://crates.io/crates/chyabrung-grpc) | those messages over gRPC |
| [`chyabrung-mqtt`](https://crates.io/crates/chyabrung-mqtt) | [MQTT](mqtt.md): client, broker and handlers for topics |
| [`chyabrung-ui`](https://crates.io/crates/chyabrung-ui) | what Rust scripts in views can use |
| [`chyabrung-testing`](https://crates.io/crates/chyabrung-testing) | everything for tests |
| [`chyabrung-cli`](https://crates.io/crates/chyabrung-cli) | the `chy` command |
| [`chyabrung-diagram`](https://crates.io/crates/chyabrung-diagram) | [diagrams](diagrams.md) of your app, installed with `chy add diagram` |
| [`chyabrung-source`](https://crates.io/crates/chyabrung-source) | reads the code of an app, for `chy` and the diagrams |

`chyabrung-core` knows nothing about databases or logins. Those crates build on it and only
use what your own code can use too, such as extractors and middleware.

## Read on

- [Choosing an architecture](architecture-choosing.md): folders, modules or microservices
- [Folders of an app](architecture-folders.md): where code belongs
- [Modules](architecture-modules.md): everything about one subject together
- [Design patterns](architecture-patterns.md): services, repositories and more
- [The life of a request](architecture-lifecycle.md): from the browser to your handler and back
- [State and services](architecture-state.md): how a handler finds the database
- [From view to browser](architecture-frontend.md): pages, live pages, scripts and builds
- [Extending Chyabrung](architecture-extending.md): replacing or adding parts
