# Factories

A factory makes models with fake data, for tests and for [seeding](seeding.md) your
database. You say once what a typical user looks like, and then make as many as you like.

## Writing a factory

```rust
use chyabrung::prelude::*;

#[model]
pub struct User {
    pub id: i64,
    pub name: String,
    pub email: String,
    pub role: String,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl Factory for User {
    fn definition(fake: &mut Faker) -> Self {
        User {
            id: 0,
            name: fake.name(),
            email: fake.email(),
            role: "member".into(),
            created_at: None,
            updated_at: None,
        }
    }
}
```

With `id: 0`, the database gives out the id. `created_at` and `updated_at` are filled in when
they are `None`.

## Making models

```rust
async fn examples(db: &Db) -> Result<()> {
    let users = User::factory().count(5).create(db).await?;        // saved, as a Vec<User>
    let user = User::factory().create(db).await?.remove(0);        // just one

    let drafts = User::factory().count(3).make();                  // not saved
    Ok(())
}
```

Change what you need with `state`:

```rust
async fn examples(db: &Db) -> Result<()> {
    let admins = User::factory()
        .count(2)
        .state(|user| user.role = "admin".into())
        .create(db)
        .await?;
    Ok(())
}
```

You can call `state` more than once. When you need the same change often, give it a name:

```rust
use chyabrung::db::FactoryBuilder;

pub fn admin() -> FactoryBuilder<User> {
    User::factory().state(|user| user.role = "admin".into())
}

async fn examples(db: &Db) -> Result<()> {
    let admins = admin().count(2).create(db).await?;
    Ok(())
}
```

`create` saves every value you set, also `guarded` columns, and runs the
[hooks](models.md#hooks) `creating` and `created`.

A field with `#[serde(skip_serializing)]` is the exception: it is not saved, so `create` fails
when its column needs a value. See [Serialization](serialization.md#fields-nobody-may-see) for
a better way to hide a field.

## With relations

Make the parent first, and pass its id on:

```rust
async fn examples(db: &Db) -> Result<()> {
    let user = User::factory().create(db).await?.remove(0);
    let posts = Post::factory().count(3).state(move |post| post.user_id = user.id).create(db).await?;
    Ok(())
}
```

## Fake data

| `fake.` | for example |
|---------|-------------|
| `name()`, `first_name()`, `last_name()` | `Maya Gurung` |
| `email()` | `maya.gurung4821@example.com` |
| `word()` | `river` |
| `sentence(5)` | `Quiet drum river spark canvas.` |
| `paragraph(3)` | three sentences |
| `number(1, 100)` | a number from 1 to 100 |
| `boolean()` | `true` or `false` |
| `slug()` | `quiet-river-7` |

Emails and slugs made by one factory call are all different.

The data is different every time. For the same data on every run, choose a number with `seed`:

```rust
fn examples() {
    let users = User::factory().count(3).seed(42).make();
}
```

## In a test

```rust
#[chyabrung::test]
async fn the_list_shows_every_user() {
    let db = test_db_with(&migrator().unwrap()).await;
    User::factory().count(3).create(&db).await.unwrap();

    let page = TestClient::new(app(db)).get("/users").send().await.assert_ok();
    assert_eq!(page.json::<Vec<User>>().len(), 3);
}
```
