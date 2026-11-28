# Migrations, seeders and factories

## Migrations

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
chy migrate               # apply pending migrations (one batch)
chy migrate:status        # applied and pending, with batch numbers
chy migrate:rollback      # undo the last batch: runs `down` (--step 2 for more)
chy migrate:fresh         # roll back everything, migrate again
```

The app also applies pending migrations when it starts, so `chy dev` keeps
the database up to date.

The schema builder writes the right SQL for the database in `.env`
(`DB_CONNECTION`), so the same migrations run on SQLite, PostgreSQL and MySQL.

### Generating migrations

| Command | Writes |
|---|---|
| `chy make:migration create_posts_table` | `schema.create("posts", ...)` with `id`, `name` and timestamps |
| `chy make:migration add_bio_to_users_table` | `schema.alter("users", ...)` adding `bio`, and `drop_column` in `down` |
| `chy make:migration anything_else` | empty `up` / `down` |
| `chy make:model Post -m` | the model and its `create_posts_table` migration |
| `chy make:resource Post --fields "title:string,body:text"` | the migration with those columns (and model, controller...) |

### Changing a table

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

Other operations: `schema.rename("old", "new")`, `schema.drop("table")`,
`schema.raw("CREATE VIEW ...")` for SQL the builder doesn't cover.

### Columns and modifiers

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

| Modifiers | |
|---|---|
| `.nullable()` | allow `NULL` |
| `.default(value)` | default value |
| `.unique()`, `.index()` | unique constraint / index |
| `.constrained()` | foreign key to the table named after the column: `user_id` → `users (id)`, `category_id` → `categories (id)` |
| `.constrained_to("users")` | foreign key to a table with another name |
| `.cascade_on_delete()`, `.null_on_delete()`, `.restrict_on_delete()` | what happens when the referenced row is deleted |

### How it works

`migrator()` in `src/lib.rs` is `Ok(chyabrung::db::migrations!())`. The macro
collects every file in `migrations/` when the app compiles, so migrations
are part of the app and nothing is read from disk at runtime. Files run in
name order (the timestamp prefix keeps that chronological), and the ones
already applied are recorded in the `chy_migrations` table with a batch number.

Because migrations are compiled into the app, `chy migrate` builds the app
and runs it in a migration mode: `migrator().run(&db)` in `src/main.rs`
performs the command and exits before the server starts. New projects
include a `build.rs` so that a migration file you add by hand is picked up
on the next build. `chy make:migration` takes care of that itself.

Each migration runs in a transaction on PostgreSQL and SQLite: if a step
fails, none of it is applied. MySQL commits table changes immediately, so
there it runs without one.

## Seeders

```sh
chy make:seeder users        # database/seeds/users.sql
chy db:seed                  # runs database/seeds/*.sql in order, then src/bin/seed.rs if present
```

In Rust:

```rust
struct DemoSeeder;

#[async_trait]
impl Seeder for DemoSeeder {
    async fn run(&self, db: &Db) -> Result<()> {
        User::factory().count(10).create(db).await?;
        Ok(())
    }
}

chyabrung::db::run_seeders(&db, &[&DemoSeeder]).await?;
```

## Factories

```rust
impl Factory for User {
    fn definition(f: &mut Faker) -> Self {
        User { id: 0, name: f.name(), email: f.email(), active: true, created_at: None, updated_at: None }
    }
}

let users = User::factory().count(5).create(&db).await?;                // persisted
let admins = User::factory().count(2).state(|u| u.role = "admin".into()).create(&db).await?;
let drafts: Vec<User> = User::factory().count(3).seed(42).make();       // not persisted, deterministic
```

`Faker` provides `name`, `first_name`, `last_name`, `email` (unique),
`word`, `sentence(n)`, `paragraph(n)`, `number(min, max)`, `boolean` and `slug`.
