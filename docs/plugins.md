# Plugins

A plugin is a part of an app in a crate of its own: pages, tables, middleware, or all of them
together. Use one from somebody else, or make one for several of your apps.

## Use a plugin

Add the crate, then two lines in `src/lib.rs`. This example uses a plugin called `reports`:

```sh
cargo add reports
```

```rust
pub fn migrator() -> Result<Migrator> {
    Ok(chyabrung::db::migrations!().with(reports::migrator()))      // its tables
}

pub fn app(db: Db, key: Key) -> App {
    App::new()
        .state(db)
        .plugin(reports::Reports::new())                            // everything else
        .routes(routes::routes)
}
```

```sh
chy db:migrate
```

A plugin without tables has no `migrator`, and needs only the `.plugin(...)` line. Its guide says
which values it takes. `chy routes` shows the routes it added.

A plugin is code in your app and can do everything your app can. Only use plugins you trust.

## Change a page of a plugin

The views of a plugin start with its name: `reports::index`. To change one, make your own file in
`views/plugins/`:

| View | Your file |
|---|---|
| `reports::index` | `views/plugins/reports/index.chy.rs` |
| `reports::parts.row` | `views/plugins/reports/parts/row.chy.rs` |

Your file gets the same values. The other pages stay as they are.

You can also show a view of a plugin in a page of yours:

```html
{% include "reports::parts.row" %}
```

## Make a plugin

Inside your app:

```sh
chy make:plugin Reports
chy dev
```

Open http://127.0.0.1:2007/reports. `chy` made a crate in `plugins/reports/` and connected it:

```text
plugins/reports/
  Cargo.toml
  build.rs           notices new files in migrations/ and views/
  src/lib.rs         the plugin
  views/             its pages
  migrations/        its tables
```

`src/lib.rs` says what it adds:

```rust
use chyabrung::plugin::{self, PluginViews};
use chyabrung::prelude::*;

pub struct Reports;

impl Plugin for Reports {
    fn name(&self) -> &'static str {
        "reports"
    }

    fn views(&self) -> PluginViews {
        plugin::views!()                     // every file in views/
    }

    fn setup(self, app: App) -> App {
        app.routes(routes)
    }
}
```

`setup` gets the app and gives it back. Everything you can do with an `App` works here:

| To add | Write in `setup` |
|---|---|
| routes | `app.routes(routes)` |
| [middleware](middleware.md), for the whole app | `app.middleware(count_visits)` |
| something handlers share | `app.state(self.client)` |
| a check for `/_chy/health` | `app.health_check("reports", check)` |
| [regular tasks](scheduling.md) | `app.schedule(tasks)` |
| another plugin | `app.plugin(Charts::new())` |

`app.views(...)` and `app.lang(...)` are for the app itself: in a plugin they would replace what
the app has set.

### Settings

Take them in `new`, or with methods of their own:

```rust
pub struct Reports {
    per_page: u32,
}

impl Reports {
    pub fn new() -> Self {
        Self { per_page: 20 }
    }

    pub fn per_page(mut self, n: u32) -> Self {
        self.per_page = n;
        self
    }
}
```

```rust
.plugin(Reports::new().per_page(50))
```

In `setup`, give them to your handlers with `app.state(...)`.

### Tables

Make a migration in the folder of the plugin, and run it from the app:

```sh
cd plugins/reports
chy make:migration create_reports_table
cd ../..
chy db:migrate
```

`for_plugin("reports")` in `migrator()` puts the name of the plugin before each migration, such as
`reports::20260105000000_create_reports_table`. The migrations of the app and all plugins run
together, in the order of their timestamps. Start the names of your tables with the name of the
plugin, so that two plugins never make the same one.

### Pages

Show a view with its full name, also in `extends` and `include`:

```rust
view("reports::index", data! { reports })
```

The views become part of the program, so there are no files to copy when the app goes live.
`{% extends "layouts.app" %}` uses the layout of the app, so your pages look like the rest. Your
guide should say that the app needs that view. `<script lang="rust">` does not work in the views
of a plugin; use JavaScript.

## Test it

Write the test in the crate of the plugin, with a small app around it. Add the test tools there
first, with `cargo add --dev chyabrung-testing`:

```rust
#[chyabrung::test]
async fn shows_the_reports() {
    let app = App::bare().plugin(Reports::new());
    TestClient::new(app).get("/reports").send().await.assert_ok();
}
```

`chy test` runs the tests of your app. For those of the plugin, run it in `plugins/reports`.

A page with `{% extends "layouts.app" %}` needs that view in the test too: make a folder with it
and add `.views(Views::new("tests/views"))`.

## Share it

A plugin is a normal crate. In its `Cargo.toml`, use a version of `chyabrung` instead of a `path`,
add a `license`, and run `cargo publish`. A plugin works with the apps that use the same
`0.x` version of Chyabrung, so publish a new version when a new `0.x` comes out.

In your guide, write the lines to add, the settings, and which views and tables it brings.

## When it does not work

| You see | Do |
|---|---|
| `the plugin ... is added twice` | remove one of the `.plugin(...)` lines. Another plugin may add it already |
| `no plugin ... with views is added` | add `.plugin(...)` in `src/lib.rs` |
| a table of the plugin does not exist | add `.with(...::migrator())` to your `migrator`, then `chy db:migrate` |
| `the migrations of the plugin ... are not in migrator()` | you removed a plugin with tables. Put `.with(...)` back, roll back, then remove it |
| two different versions of crate `chyabrung` | use a version of the plugin for your version of Chyabrung |
