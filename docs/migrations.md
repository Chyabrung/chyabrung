# Migrations, seeders and factories

## SQL migrations

```sh
chy make:migration create_posts_table
# migrations/20250101120000_create_posts_table.up.sql
# migrations/20250101120000_create_posts_table.down.sql
chy migrate               # apply pending migrations (one batch)
chy migrate:status
chy migrate:rollback      # undo the last batch   (--step 2 for more)
chy migrate:fresh         # roll back everything, migrate again
```

Applied migrations are recorded in `chy_migrations` with a batch number.
Each migration runs in a transaction on PostgreSQL and SQLite. MySQL DDL
auto-commits, so there it runs without one.

## Rust migrations with the schema builder

```rust
use chyabrung::db::{Migration, Migrator, Schema};

struct CreatePosts;

impl Migration for CreatePosts {
    fn name(&self) -> &str { "20250101120000_create_posts" }
    fn up(&self, s: &mut Schema) {
        s.create("posts", |t| {
            t.id();                                           // auto-increment primary key
            t.foreign_id("user_id").references("users", "id").on_delete("cascade").index();
            t.string("title");
            t.string_len("slug", 120).unique();
            t.text("body");
            t.boolean("published").default(false);
            t.integer("views").default(0);
            t.json("meta").nullable();
            t.timestamps();                                   // created_at, updated_at
            t.soft_deletes();                                 // deleted_at
            t.unique_on(&["user_id", "slug"]);
        });
    }
    fn down(&self, s: &mut Schema) { s.drop("posts"); }
}

let migrator = Migrator::new()
    .add(CreatePosts)
    .dir("migrations")?;            // mix in SQL files
migrator.run(&db).await?;           // e.g. at startup
```

Column types: `id`, `string`, `string_len`, `text`, `integer`, `big_integer`, `decimal`,
`float`, `boolean`, `json`, `timestamp`, `date`, `uuid`, `binary`,
`foreign_id`. Modifiers: `nullable`, `unique`, `index`, `default`,
`references`, `on_delete`. Other operations: `alter` (add or drop columns),
`rename`, `drop_if_exists`, `raw`.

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
