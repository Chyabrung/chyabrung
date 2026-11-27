# migrations/

SQL files that create and change your database tables. Each change is a pair:

- `<timestamp>_<name>.up.sql` applies the change (e.g. `CREATE TABLE`)
- `<timestamp>_<name>.down.sql` undoes it (e.g. `DROP TABLE`)

They run in timestamp order, each one only once.

| Command | What it does |
|---|---|
| `chy make:migration add_bio_to_users` | create a new, empty pair |
| `chy make:model Comment -m` | create a model and its `create_comments_table` migration |
| `chy migrate` | apply new migrations (the app also does this when it starts) |
| `chy migrate:status` | list applied and pending migrations |
| `chy migrate:rollback` | undo the last batch |
| `chy migrate:fresh` | drop everything and start again (development only) |

Never edit a migration that has already run on a shared or production
database: add a new one instead.
