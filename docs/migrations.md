# Migrations

A migration is one file in `migrations/` with two functions: `up` makes a
change to the database and `down` undoes it.

```sh
chy make:migration create_posts_table
# migrations/20261128103000_create_posts_table.rs
```

```rust
use chyabrung::db::Schema;

/// Run the migration: create the `posts` table.
pub fn up(schema: &mut Schema) {
    schema.create("posts", |table| {
        table.id();                                                       // auto-increment primary key
        table.foreign_id("user_id").constrained().cascade_on_delete();    // users.id
        table.string("title");
        table.string_len("slug", 120).unique();
        table.text("body");
        table.boolean("published").default(false);
        table.integer("views").default(0);
        table.json("meta").nullable();
        table.timestamps();                                               // created_at, updated_at
        table.soft_deletes();                                             // deleted_at
        table.unique_on(&["user_id", "slug"]);
    });
}

/// Reverse the migration.
pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("posts");
}
```

```sh
chy db:migrate            # apply pending migrations (one batch)
chy db:status             # applied and pending, with batch numbers
chy db:rollback           # undo the last batch: runs `down` (--step 2 for more)
chy db:refresh            # roll back everything with `down`, migrate again
chy db:fresh              # drop every table, migrate again
```

`db:refresh` and `db:fresh` delete all data. When `APP_ENV` is `production` they
stop unless you add `--force`. `db:fresh` also drops tables that no migration
made, and works when a `down` is missing or broken.

The app also applies pending migrations when it starts, so `chy dev` keeps
the database up to date.

The schema builder writes the right SQL for the database in `.env`
(`DB_CONNECTION`), so the same migrations run on PostgreSQL, MySQL and SQLite.

## Generating migrations

| Command | Writes |
|---|---|
| `chy make:migration create_posts_table` | `schema.create("posts", ...)` with `id`, `name` and timestamps |
| `chy new my-app` | `create_users_table` and `create_sessions_table`, ready to run |
| `chy make:migration create_sessions_table` | a table the framework uses, with its columns. Also for `cache`, `api_tokens`, `two_factor` and `passkeys` |
| `chy make:migration add_bio_to_users_table` | `schema.alter("users", ...)` adding `bio`, and `drop_column` in `down`. For several columns: `add_bio_and_city_to_users_table` |
| `chy make:migration anything_else` | empty `up` / `down` |
| `chy make:model Post -m` | the model and its `create_posts_table` migration |
| `chy make:resource Post --fields "title:string,body:text"` | the migration with those columns (and model, controller...) |

## Changing a table

```rust
pub fn up(schema: &mut Schema) {
    schema.alter("users", |table| {
        table.string("bio").nullable();
        table.drop_column("nickname");
    });
}

pub fn down(schema: &mut Schema) {
    schema.alter("users", |table| {
        table.drop_column("bio");
        table.string("nickname").nullable();
    });
}
```

A new column that is not `.nullable()` needs a `.default(..)` when the table already has
rows. SQLite asks for one even on an empty table: without it, the column allows `NULL`
there, and Chyabrung warns about it.

### Rename or change a column

```rust
schema.alter("posts", |table| {
    table.rename_column("body", "content");
    table.string_len("title", 200).nullable().change();   // a new type for `title`
});
```

End a line with `.change()` when the table already has the column. Write the column as it
should be from now on: a `.nullable()` or `.default(..)` you leave out is taken away. The rows,
indexes, unique rules and the foreign key stay. Write `.constrained()` again only to replace the
foreign key with another one.

- Renames happen first, so use the new name in the rest of the same `alter`.
- The values must fit the new type. Text like `"abc"` can't become a number.
- On SQLite, a changed column that is not `.nullable()` and has no `.default(..)` allows `NULL`.
- On SQLite, a column with a foreign key can't have a `.default(..)` when the table already has
  rows. Make it `.nullable()` and fill in the rows with `schema.raw("UPDATE ...")`.

### Drop an index, unique rule or foreign key

```rust
schema.alter("posts", |table| {
    table.drop_index(&["title"]);               // made with `.index()` or `index_on`
    table.drop_unique(&["user_id", "slug"]);    // made with `.unique()` or `unique_on`
    table.drop_foreign("user_id");              // the column stays
});
```

Name the columns, not the index: Chyabrung finds it. This is what `down` needs after an `up` that
added one. On MySQL, drop the foreign key of a column before its index.

An index is named after its table and columns, like `posts_title_index`. When you rename one of
them, the index gets the new name too.

### Choose the primary key

Most tables use `table.id()`. For another key:

```rust
schema.create("files", |table| {
    table.uuid("id").primary();                  // a UUID instead of a number
    table.string("name");
});

schema.create("role_user", |table| {
    table.foreign_id("user_id").constrained().cascade_on_delete();
    table.foreign_id("role_id").constrained().cascade_on_delete();
    table.primary(&["user_id", "role_id"]);      // two columns together
});
```

Other operations: `schema.rename("old", "new")`, `schema.drop("table")`,
`schema.raw("CREATE VIEW ...")` for SQL the builder doesn't cover.

## Columns and modifiers

| Columns | |
|---|---|
| `id()` | auto-increment primary key |
| `string(name)`, `string_len(name, n)` | `VARCHAR(255)` / `VARCHAR(n)` |
| `text(name)` | long text |
| `integer`, `big_integer`, `float`, `decimal(name, p, s)` | numbers |
| `boolean(name)` | true / false |
| `json`, `timestamp`, `date`, `uuid`, `binary` | |
| `foreign_id(name)` | a `BIGINT` that points at another table's `id` |
| `timestamps()` | `created_at`, `updated_at` |
| `soft_deletes()` | `deleted_at` |
| `index_on(&[..])`, `unique_on(&[..])` | indexes over several columns |
| `primary(&[..])` | a primary key over several columns |

| Modifiers | |
|---|---|
| `.nullable()` | allow `NULL` |
| `.default(value)` | default value |
| `.unique()`, `.index()` | unique constraint / index |
| `.primary()` | the primary key, instead of `id()` |
| `.change()` | change a column the table already has |
| `.constrained()` | foreign key to the table named after the column: `user_id` → `users (id)`, `category_id` → `categories (id)` |
| `.constrained_to("users")` | foreign key to a table with another name |
| `.cascade_on_delete()`, `.null_on_delete()`, `.restrict_on_delete()` | what happens when the referenced row is deleted |

## When a model and its table differ

`chy dev` compares your `#[model]` structs with the real tables each time the app
has started, and shows what does not match and how to fix it:

```
! Post.subtitle (src/models/post.rs:4) — the table `posts` has no such column: run `chy make:migration add_subtitle_to_posts_table`, or mark the field #[not_column]
```

It finds missing tables and columns, fields of another type than their column, columns
that can be NULL without an `Option` field, required columns the model does not have, and
migrations that were changed after they had run. `chy doctor` makes the same check.
Models of apps with one database for each tenant are left out.

## How it works

`migrator()` in `src/lib.rs` is `Ok(chyabrung::db::migrations!())`. The macro
collects every file in `migrations/` when the app compiles, so migrations
are part of the app and nothing is read from disk at runtime. Files run in
name order (the timestamp prefix keeps that chronological), and the ones
already applied are recorded in the `chy_migrations` table with a batch number.

Because migrations are compiled into the app, `chy db:migrate` builds the app
and runs it in a migration mode: `migrator().run(&db)` in `src/main.rs`
performs the command and exits before the server starts. New projects
include a `build.rs` so that a migration file you add by hand is picked up
on the next build. `chy make:migration` takes care of that itself.

Each migration runs in a transaction on PostgreSQL and SQLite: if a step
fails, none of it is applied. MySQL commits table changes immediately, so
a failed migration can stay half done.

Several servers can migrate at the same time, for example when they start
together: one runs each migration while the others wait.

To run the tables of a [plugin](plugins.md) too, add `.with(reports::migrator())`.

## Filling the tables

See [Seeding](seeding.md) for rows to start with, and [Factories](factories.md) for fake data.
