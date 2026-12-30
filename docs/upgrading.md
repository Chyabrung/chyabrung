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
4. **Change what the new version asks for.** Look at [the changes below](#from-030-to-031)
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

## What a version number means

| From | To | What to expect |
|---|---|---|
| 0.3.0 | 0.3.1 | Fixes and additions. |
| 0.2.9 | 0.3.0 | Some code may need changes. They are listed on this page. |

`chyabrung = { version = "0.3" }` in `Cargo.toml` accepts every 0.3 version and never 0.4.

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
