# migrations/

The changes to your database tables, one file per change. Each file has two
functions: `up` makes the change and `down` undoes it.

```rust
use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {
    schema.create("comments", |table| {
        table.id();
        table.foreign_id("post_id").constrained().cascade_on_delete(); // posts.id
        table.text("body");
        table.boolean("approved").default(false);
        table.timestamps();                                              // created_at, updated_at
    });
}

pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("comments");
}
```

They run in file-name order (the timestamp prefix), each one only once, and
work the same on SQLite, PostgreSQL and MySQL (switch with `DB_CONNECTION`
in `.env`).

| Command | What it does |
|---|---|
| `chy make:migration create_comments_table` | a new migration, with the table pre-filled |
| `chy make:migration add_bio_to_users_table` | a migration that adds a column (`schema.alter`) |
| `chy make:model Comment -m` | a model and its migration |
| `chy migrate` | apply new migrations (the app also does this when it starts) |
| `chy migrate:status` | list applied and pending migrations |
| `chy migrate:rollback` | undo the last batch (runs `down`) |
| `chy migrate:fresh` | drop everything and start again (development only) |

Columns: `id`, `string`, `string_len`, `text`, `integer`, `big_integer`,
`float`, `decimal`, `boolean`, `json`, `timestamp`, `date`, `uuid`, `binary`,
`foreign_id`, `timestamps`, `soft_deletes`. Modifiers: `nullable()`,
`unique()`, `index()`, `default(..)`, `constrained()`, `cascade_on_delete()`.
Change a table with `schema.alter("users", |table| { table.string("bio").nullable(); })`.

Never edit a migration that has already run on a shared or production
database: add a new one instead.
