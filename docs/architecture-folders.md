# Folders of an app

`chy new` makes a small app. More folders appear when you need them, mostly by a `chy make`
command.

## A new app

```text
my-app/
  src/
    main.rs          starts the app: settings, database, migrations, server
    lib.rs           the app: its services, middleware and routes
    models/
      user.rs        the users of your app
    routes/
      web.rs         pages
      api.rs         the JSON API, under /api
  views/             HTML pages, and layouts/ and errors/
  migrations/        the tables of the database
  public/            files for the browser, under /assets
  style/app.css      your styles, made into public/app.css
  tests/             tests
  chyabrung.toml     settings that may be shared
  .env               settings of this computer, and secrets
```

### Why both `main.rs` and `lib.rs`?

`main.rs` starts the program and is the only file that knows about the real database and the
port. `lib.rs` describes the app, in a function that gets the database as an argument:

```rust
pub fn app(db: Db, key: Key) -> App {
    App::new()
        .state(db)
        .middleware(logger())
        .middleware(sessions(key))
        .static_files("/assets", "public")
        .routes(routes::routes)
}
```

So a [test](testing.md) can make the same app with a test database.

## As it grows

| Folder | Has | Made by |
|---|---|---|
| `src/models/` | a struct for each table | `chy make:model` |
| `src/controllers/` | the handlers of one subject together | `chy make:controller` |
| `src/requests/` | what a form or API call may contain | `chy make:request` |
| `src/policies/` | who may do what | `chy make:policy` |
| `src/services/` | work that several handlers share | `chy make:service` |
| `src/repositories/` | the queries of a model | `chy make:repository` |
| `src/modules/` | everything about one subject, in a folder | `chy make:module` |
| `src/jobs/` | work in the background | `chy make:job` |
| `src/mail/` | emails | `chy make:mail` |
| `src/notifications/` | what users are told | `chy make:notification` |
| `src/live/` | live pages | `chy make:live` |
| `src/schedule.rs` | what runs at fixed times | `chy make:schedule` |
| `src/messages.rs` | messages between services | `chy make:messages` |
| `plugins/` | [parts that other apps can use too](plugins.md) | `chy make:plugin` |
| `lang/` | texts in several languages | you |

`chy make:resource Post` makes the model, migration, request, controller, route and test at once.

These are habits, not rules. Only `views/`, `lang/`, `migrations/` and `public/` are looked for
by name, and most of those you can change. Your Rust code may be anywhere.

Would you rather have everything about orders in one folder? See [Modules](architecture-modules.md).

## Where does my code go?

| It is about | Put it in |
|---|---|
| what comes in and what goes out | the handler |
| whether the input is right | the request type, with [validation](validation.md) |
| who may do it | a [policy](authorization.md) |
| a rule about one kind of data | the [model](models.md) |
| something several handlers do | a [service](architecture-patterns.md#service) |
| something slow, or that must be tried again | a [job](jobs.md) |
| how it looks | the [view](views.md) |

Start with everything in the handler. Move a part out when a second place needs it, or when
the function gets hard to read.

## Folders you don't write in

| Folder | Has |
|---|---|
| `target/` | what the Rust compiler makes |
| `dist/` | scripts, components and compressed files for the browser |
| `storage/` | uploads, and the file cache |

`target/` and `dist/` can always be made again. `storage/` can't: it has the files of your
users.
