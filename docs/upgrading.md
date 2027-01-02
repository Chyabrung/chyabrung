# Upgrading

There are two things to update: the `chy` command on your computer, and Chyabrung in
each of your apps.

```sh
chy self-update   # once per computer

cd my-app
chy upgrade       # in each app
```

An app keeps its version until you run `chy upgrade` in it, so a new `chy` never changes
your apps by itself.

## Which version do I have?

```sh
chy --version           # the command
cargo tree -i chyabrung # the app, in its folder
```

`chy dev` also tells you when an app is older than your `chy`. The newest version is on
[crates.io](https://crates.io/crates/chyabrung), and every version is listed in the
[release notes](https://github.com/Chyabrung/chyabrung/releases).

## Upgrade an app, step by step

1. **Save your work.** Commit your changes, so you can go back.
2. **Update the command:**

   ```sh
   chy self-update
   ```
3. **Update the app**, in its folder:

   ```sh
   chy upgrade
   ```

   This changes the version in `Cargo.toml` and `Cargo.lock`. Your own code stays as it is.
4. **Change what the new version asks for.** Look at [the changes below](#from-040-to-041)
   between your old version and the new one. The compiler names what is left.
5. **Check that it works:**

   ```sh
   chy check   # the views
   chy test    # your tests
   chy dev     # look at it in the browser
   ```
6. **Update your live app:**

   ```sh
   chy deploy
   ```

Working with others? Commit `Cargo.toml` and `Cargo.lock`. Everybody else runs
`chy self-update` once.

## Move to a new major version

A new major version, like 2.0 after 1.4, can remove or rename things. So `chy upgrade`
stays on your major version and takes its newest release. The step from 0.x to 1.0 counts as
a new major version too. To move, read the changes on this page first, then run:

```sh
chy upgrade --major
```

Not ready yet? Your app keeps working as it is. A new `chy` writes code for the new version
though, so keep the `chy` that fits your app:

```sh
cargo install chyabrung-cli --locked --version "^1"
```

[Supported versions](support.md) says how long an older version still gets fixes.

## What a version number means

| From | To | What to expect |
|---|---|---|
| 0.4.2 | 0.4.3 | New features, and many fixes. Some code may need changes. They are listed on this page. |
| 0.4.1 | 0.4.2 | One crate has a new name. Apps need no changes. |
| 0.4.0 | 0.4.1 | Many new features, and fixes. Some code may need changes. They are listed on this page. |
| 0.3.1 | 0.4.0 | New features and fixes. Some code may need changes. They are listed on this page. |
| 0.3.0 | 0.3.1 | Fixes and additions. |
| 0.2.9 | 0.3.0 | Some code may need changes. They are listed on this page. |

`chyabrung = { version = "0.4" }` in `Cargo.toml` accepts every 0.4 version and never 0.5.
Before 1.0, a small step like 0.4.0 to 0.4.1 can need changes too, so read this page also before you
run `cargo update`.

From 1.0 on, the numbers are a promise:

| Release | What it brings | Your code |
|---|---|---|
| 1.0.0 to 1.0.1 | Fixes | Keeps working |
| 1.0.1 to 1.1.0 | New features. Old names may be marked as deprecated: the compiler shows a warning with the new name. | Keeps working |
| 1.4.0 to 2.0.0 | Things can be removed or renamed | May need changes, listed on this page |

A security problem is the one exception: if closing it needs a change in how something
works, that can come in a small release. The release notes then say so.

## From 0.4.2 to 0.4.3

```sh
chy self-update
chy upgrade       # in each app
```

`cargo update` brings 0.4.3 into an app too.

New: [`chy add tenancy`](tenancy.md#set-it-up) asks whether your tenants share one database or have one
each, and sets the app up. `chy tenant:create acme` adds a tenant, with its database.

New: [MQTT](mqtt.md) has a crate of its own, `chyabrung-mqtt`, with a client and a [broker](mqtt-broker.md) for
MQTT 3.1.1 and 5. `chy add mqtt` adds it. Services with `MESSAGES_URL=mqtt://..` use it without a change
in your code. A message is now confirmed when its handler is done, so a crash does not lose it. A
service no longer sends an answer to a topic it listens to itself, or one that begins with `$`.

New: [`edit`](models.md#edit-or-save) saves only the columns you change. `save()` still writes every
column, except `deleted_at`: use `delete()` and `restore()` for that.

`create` no longer takes an `id` from the data when the database counts it up. For trusted data, use
`force_create`, or put `id` in `fillable`.

A text that looks like a list, such as `[]`, now stays a text when you read a row without a type. On
SQLite and MariaDB, JSON columns are then texts too. Fields of models and structs still get the
parsed value.

A transaction on PostgreSQL returns an error when a statement in it failed and you went on. Before, it
said that all was well, but nothing was saved. Put a statement that may fail in
[a transaction of its own](database.md#a-transaction-inside-a-transaction).

`insert_many` gives a left out column its default, where it was `NULL` before. A bulk `update` of a
model sets `updated_at`. When the `created` hook returns an error, the new row is removed.
`user.roles().create(..)` links the new role to the user. `where_not_in` with a `NULL` in the list now
finds rows.

`#[serde(rename)]` on a field of a model names its column too. `RelationDef` has the new fields
`related_columns` and `related_json`, `Value` the new kind `Json`, and `Envelope` of jobs the field `tenant`. This only matters if your code builds or matches them.

`image()` finds the files of a public disk itself. Remove
`.static_files("/storage", "storage/app/public")` if you added it for that: an app with both now
refuses to start, because the disk's protection against HTML files was off. Empty
`storage/cache/images` once; the smaller pictures are made again.

[Tenants](tenancy.md) are kept apart in more places. In a request of a tenant, models with a
`tenant_id` field only see the rows of that tenant; use `without_tenant` for all rows. The cache, rate
limits and live updates are separate for each tenant, and `absolute_url` gives the address of the
tenant. Logging in behind `tenant_guard()` needs `.in_this_tenant()` in `User::identity`, and a worker for
tenants with their own databases needs `.tenants(..)`. `x.acme.example.com` no longer opens `acme`.

The `image` rule now refuses files without a readable size. In tests, use `TestFile::image`.

## From 0.4.1 to 0.4.2

```sh
chy self-update
chy upgrade       # in each app
```

The crate behind [Rust scripts in views](views.md) is now called `chyabrung-ui`. Before, it was
`chyabrung-browser`. `chy` adds it for you, so your views and your `Cargo.toml` stay as they are.

## From 0.4.0 to 0.4.1

```sh
chy self-update
chy upgrade       # in each app
```

`cargo update` brings 0.4.1 into an app too. Most apps need no changes. Look at yours if it has one
of these: a migration with `tables!()`, several `.middleware(...)` on one route, a field named like
`orders_sum_total`, a `Vec<u8>` in a model, or your own `SessionStore`.

The migrations of the framework show their columns now, and the `tables!()` macro is gone. If a
file in your `migrations/` holds such a line, put the columns there instead. See
[Migrations with `tables!()`](#migrations-with-tables). Your database does not change.

`save()`, `fill()` and factories now also store fields with `#[serde(skip_serializing)]`, such
as a password hash. Before, they left them out without a word. If you changed such a column with a
query because of this, that still works. A model that went to JSON and back has lost those
fields: call `refresh()` before you save it.

A `Vec<u8>` field now belongs to a `binary` column. Before, it was written as a list of numbers.
If you keep such a list in a `json` column, use `Vec<u16>` or `Vec<i64>`.

`chy make:resource` makes a `String` with a `decimal` column for `price:decimal`. Before, it was
an `f64`, which is not exact. It also knows `uuid` and `json`.

The [`timeout`](middleware.md) middleware answers `503` instead of `408`. A `408` tells browsers
that they were too slow and may send the request again. Change tests and clients that look for `408`.

A transaction inside a transaction now undoes only its own changes when it fails, and the outer
one can go on. Return the error with `?` to undo everything. See
[Database](database.md#a-transaction-inside-a-transaction).

JSON logs no longer have `span`, which repeated the last entry of `spans`. If you search your logs
for `span.request_id`, look in `spans` instead.

A worker keeps a job it does not know for a day before it counts as failed. See
[Failed jobs](jobs.md#failed-jobs).

Several `.middleware(...)` on one route now run in the order you wrote them, as in a group and as
`chy routes` shows them. Before, the last one ran first. Look at routes with more than one:
`.middleware(require_auth()).middleware(require_role("admin"))` is the right order.

The [global scope](models.md#scopes) of a model now also holds when another model loads it with
`with` or `load`, or uses `with_count`, `has` or `where_has`. Before, those saw the hidden rows
too. To see them, ask the relation: `user.posts().without_global_scope().get().await?`.

A field like `orders_sum_total` next to a relation `orders` is now filled by
[`with_sum`](relationships.md#counting-and-filtering) and is not a column. The same goes for
`orders_avg_...`, `orders_min_...`, `orders_max_...` and `orders_exists`. If your table has such a
column, rename the relation field: `#[has_many] pub all_orders: Vec<Order>`.

`has`, `where_has` and `with_count` now work on a model that relates to itself, like a comment with
replies. Before, they gave wrong rows. Inside `where_has` on such a relation, write column names
without the table.

New in relations: [choose, sort and limit](relationships.md#only-some-rows) the rows you load,
[load on a whole list](relationships.md#on-models-you-already-have),
[sums and other totals](relationships.md#counting-and-filtering), and
[load what a polymorphic row belongs to](relationships.md#polymorphic-relations).

`RouteInfo` has two new fields, `version_header` and `handler`. This only matters if your code builds one.
The same goes for `RelationDef` with `related_scope`, and with `Envelope` of a job, which has `unknown_since`. `RelationKind` has the new kind `MorphTo`.

New in routes: [rules for parameters](routing.md#rules-for-parameters),
[optional parameters](routing.md#optional-parameters), [API versions](routing.md#api-versions)
and [controllers that are added automatically](routing.md#add-controllers-automatically).

New in migrations: [rename or change a column](migrations.md#rename-or-change-a-column) and
[choose the primary key](migrations.md#choose-the-primary-key). Give your many-to-many tables a
[primary key over both columns](relationships.md), so that a link is never made twice.

New apps start with a `User` model, the tables `users` and `sessions`, and sessions in the
database. Your existing app stays as it is.

WebSockets, GraphQL and gRPC have their own crates: `chyabrung-ws`, `chyabrung-graphql` and
`chyabrung-grpc`. Apps use them as before, through `chyabrung`. Only code that uses the
smaller crates directly changes: `chyabrung_core::ws` is now `chyabrung_ws`,
`chyabrung_core::graphql` is `chyabrung_graphql` and `chyabrung_services::Grpc` is
`chyabrung_grpc::Grpc`. `route.graphql(...)` now needs
`use chyabrung::prelude::*` or `use chyabrung::graphql::GraphQLRoute`.

`chy routes` now shows the handler of each route, and says what a route asks for: `require_auth` or `require_role(admin)`, instead of `guard`.

New: [plugins](plugins.md), parts of an app in a crate of their own.

New: [diagrams](diagrams.md). `chy diagram er` shows your tables and how they belong together, and
`chy diagram routes` your routes and what answers them.

New: [notifications](notifications.md), by email, in a list on your site or through your own channel.

New: a login API with [`chy make:auth`](auth.md#a-login-api-in-one-command),
[sessions in the database](auth.md#sessions-in-the-database),
[remember me](auth.md#remember-me), [log out other devices](auth.md#log-out-other-devices),
[a list of devices](auth.md#a-list-of-devices) and
[tokens for mobile apps](auth.md#login-for-mobile-apps).

If you wrote a `SessionStore`, `load` now returns `Result<Option<(String, Data)>>`. Return an error
when the store cannot be reached: before, such a moment logged the visitor out. `Identity` has a new
field, `device`; this only matters if your code lists all of its fields.

### Migrations with `tables!()`

Keep the name of the file, so that it does not run again. Replace only what is in it.

`chyabrung::db::cache::tables!();` becomes:

```rust
use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {
    schema.create("cache", |table| {
        table.string("cache_key").primary();
        table.text("value");
        table.big_integer("expires_at").index();
    });
    schema.create("cache_locks", |table| {
        table.string("lock_key").primary();
        table.string("owner");
        table.big_integer("expires_at").index();
    });
}

pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("cache_locks");
    schema.drop_if_exists("cache");
}
```

`chyabrung::auth::api_tokens::tables!();` becomes:

```rust
use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {
    schema.create("api_tokens", |table| {
        table.id();
        table.string("user_id").index();
        table.string("name");
        table.string("token_hash").unique();
        table.text("permissions").nullable();
        table.timestamp("last_used_at").nullable();
        table.timestamp("expires_at").nullable();
        table.timestamp("created_at");
    });
}

pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("api_tokens");
}
```

`chyabrung::two_factor::tables!();` becomes:

```rust
use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {
    schema.create("two_factor", |table| {
        table.id();
        table.string("user_id").unique();
        table.text("secret");
        table.boolean("enabled").default(false);
        table.text("recovery_codes");
        table.big_integer("last_step").default(0);
        table.big_integer("attempts").default(0);
        table.big_integer("attempts_until").default(0);
    });
}

pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("two_factor");
}
```

`chyabrung::auth::passkeys::tables!();` becomes:

```rust
use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {
    schema.create("passkeys", |table| {
        table.id();
        table.string("user_id").index();
        table.string("name");
        table.string("handle");
        table.string("credential_hash").unique();
        table.text("credential");
        table.timestamp("last_used_at").nullable();
        table.timestamp("created_at");
    });
    schema.create("passkey_challenges", |table| {
        table.id();
        table.string("challenge").unique();
        table.string("user_id").nullable();
        table.text("state");
        table.big_integer("expires_at").index();
    });
}

pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("passkey_challenges");
    schema.drop_if_exists("passkeys");
}
```

## From 0.3 to 0.4

`sum` now gives the type you ask for, like `max` and `min`, so that large totals stay
exact. If the compiler asks for a type, write it:

| Before | Now |
|---|---|
| `let sum = db.table("orders").sum("total").await?;` | `let sum: f64 = db.table("orders").sum("total").await?;` |

For money, use `i64` (a column in cents) or `String` (a `DECIMAL` column).

Two things now do what they say, so check your code if you use them:

- `schema.alter` creates the foreign keys you ask for with `.constrained()`. Before, only
  `schema.create` did. Migrations that already ran are not run again, so add a missing key
  to an existing database with `schema.raw("ALTER TABLE ...")` in a new migration.
- `chunk` keeps to the `limit` and `offset` of its query. Before, it went through all rows.

`chy upgrade` no longer moves an app to a new major version by itself. See
[Move to a new major version](#move-to-a-new-major-version).

New, and only there when you use it: [GraphQL](graphql.md), messages between
[several services](services.md), [idempotency](idempotency.md) for orders and payments, and
tests [in a browser](testing-browser.md), [with snapshots](testing-snapshots.md) and
[under load](testing-load.md).

## From 0.3.0 to 0.3.1

Most apps have nothing to change.

In production, the JSON of a server error (500 and above) no longer contains the
`details` you add with `.with_details(...)`, and your own error views do not get them
either. They could tell visitors about the inside of your app. You still see them while
developing, and your error reports still have them. Does a client read `error.details`?
Send it a 4xx error, which keeps its details. See [Error handling](error-handling.md).

## From 0.2 to 0.3

If your app has no rate limits and no scheduled tasks, there is nothing to change.

### Rate limits

| Before | Now |
|---|---|
| `rate_limit(300, Duration::from_secs(60))` | `Throttle::per_minute(300)` |
| `rate_limit(100, 5.minutes())` | `Throttle::per(100, 5.minutes())` |
| `.key_by(\|req\| ..)` | a [limit that depends on the user](rate-limiting.md#a-limit-that-depends-on-the-user) |

```rust
App::new().middleware(Throttle::per_minute(300))
```

`.store(..)` and `.trust_proxy(..)` work as before. A logged-in user is now counted by their
account instead of their address. See [Rate limiting](rate-limiting.md).

### Scheduled tasks

`Scheduler` is gone. Tasks now run inside your app, with no extra code in `main`:

```sh
chy make:schedule
```

Move your tasks to the new `src/schedule.rs`, and remove the old `Scheduler`:

```rust
pub fn schedule(schedule: &mut Schedule) {
    schedule.call(clean_up).cron("0 3 * * *");
    schedule.call(send_heartbeat).every_minute();
}
```

| Before | Now |
|---|---|
| `.cron("0 3 * * *", "clean-up", \|\| ..)?` | `schedule.call(clean_up).cron("0 3 * * *")` |
| `.every(1.minute(), "heartbeat", \|\| ..)` | `schedule.call(heartbeat).every_minute()` |
| a task that dispatches a job | `schedule.job(Heartbeat).every_minute()` |
| `.on_one_server(&queue)` | `.on_one_runner()` on the task |
| `.run_until(..)` in `main` | not needed |

See [Scheduling](scheduling.md).

### New, when you want it

None of these change your app until you use them: [live pages](live.md),
[React components](react.md), [scheduling](scheduling.md) and
[AI agents](ai-agents.md).

## From 0.2.8 to 0.2.9

Coming from an older 0.2? Make these changes too.

| What | Change |
|---|---|
| Rust | Version 1.94 or newer: `rustup update` |
| SQLite | Now chosen by you: set `DB_CONNECTION=sqlite` in `.env` and add the `sqlite` feature |
| Database commands | `chy migrate` is `chy db:migrate`, and `migrate:rollback`, `migrate:status`, `migrate:fresh` are `db:rollback`, `db:status`, `db:fresh` |
| Files | `storage::put(..)` and `storage::disk("s3")?` replace `Storage`. See [File storage](storage.md) |
| Compression | Remove `.middleware(compression())`: it is automatic |
| Deploying | `chy deploy` reads the `[deploy]` section in `chyabrung.toml`. See [Deployment](deployment.md) |

For versions before 0.2.8, follow the
[release notes](https://github.com/Chyabrung/chyabrung/releases) one version after
another.

## Stay on a version, or go back

To keep an app on exactly one version, write `=` before it, for `chyabrung` and
`chyabrung-testing`:

```toml
chyabrung = { version = "=0.2.9", features = ["postgres", "auth"] }
```

Commit `Cargo.lock` too, and do not run `cargo update`. Chyabrung has several crates, and that file
keeps all of them on the same version.

To undo an upgrade you have not committed:

```sh
git restore Cargo.toml Cargo.lock
```

If the new version is already live, `chy deploy:rollback` brings the
[earlier release](deployment.md) back.

## When something goes wrong

| You see | Do this |
|---|---|
| `chy self-update` fails | `cargo install chyabrung-cli --locked --force` |
| `chy` still shows the old version | Open a new terminal |
| An error about the Rust version | `rustup update` |
| `no Cargo.toml here` | Go to the folder of your app first |
| `cannot find` something after the upgrade | Look for its name on this page |
| An error you cannot explain | `chy doctor` checks your setup |
| Still stuck | [Open an issue](https://github.com/Chyabrung/chyabrung/issues) with the message |
