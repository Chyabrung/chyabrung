# Mutators and casts

A database knows text, numbers and dates. Your code wants more: a status that can only be
"draft" or "published", settings with names, an email that is always in small letters.

- A **cast** turns a column into a richer Rust type. You choose it with the type of the field.
- An **accessor** is a value worked out from the columns, such as a full name.
- A **mutator** changes a value before it is saved.

## Casts

Write the type you want, and the column is converted when it is read and when it is saved:

```rust
#[model]
pub struct Post {
    pub id: i64,
    pub title: String,
    pub published: bool,                 // also from 0 and 1
    pub views: u32,
    pub status: Status,                  // text, see below
    pub tags: Vec<String>,               // JSON
    pub settings: Settings,              // JSON
    pub publish_on: Option<Date>,        // NULL is None
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}
```

| field | column in the migration |
|-------|-------------------------|
| `bool` | `boolean` |
| `i64`, `i32`, `u32` | `integer`, `big_integer` |
| `f64` | `float` |
| `String` | `string`, `text`, also `decimal` |
| `Uuid` (`use chyabrung::str::Uuid;`) | `uuid` |
| `Vec<u8>` | `binary` |
| `Timestamp`, `Date` | `timestamp`, `date` ([Dates and times](time.md)) |
| an enum | `string` |
| any other `Vec<...>`, a struct, `JsonValue` | `json` |
| `Option<...>` of any of these | the same, with `.nullable()` |

When a value in the database doesn't fit the type, the query fails with an error that names
the model and the problem.

Money is safest as a whole number of the smallest unit (cents, paisa) in an `i64`. A `decimal`
column is read as a `String`, so no digit is lost. (SQLite is the exception: it has no exact
decimals, so use cents there.)

### Enums

A column that can only have a few values is best an enum. Then Rust knows every
possible value, and a typo doesn't compile:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Draft,
    InReview,                            // "in_review" in the database
    Published,
}
```

```rust
async fn publish(id: i64) -> Result<Post> {
    let mut post = Post::find(id).await?;
    if post.status == Status::Draft {
        post.edit(|post| {
            post.status = Status::Published;
            Ok(())
        })
        .await?;
    }
    Ok(post)
}
```

To use it in a query too, say how it becomes a database value:

```rust
impl From<Status> for Value {
    fn from(status: Status) -> Self {
        Value::from_json(json!(status))
    }
}

async fn drafts() -> Result<Vec<Post>> {
    Post::query().where_("status", Status::Draft).get().await
}
```

Without this, write the text: `where_("status", "draft")`.

### Structs in a JSON column

Values that belong together and are only used by your code fit in one JSON column:

```rust
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: String,
    pub comments: bool,
}
```

```rust
async fn close_comments(id: i64) -> Result<()> {
    let mut post = Post::find(id).await?;
    post.edit(|post| {
        post.settings.comments = false;
        post.tags.push("closed".into());
        Ok(())
    })
    .await
}
```

`#[serde(default)]` lets you add a field later: rows saved before get the default value.

Use normal columns for values you want to search or sort by.

## Accessors

A value you can work out needs no column. Write a method:

```rust
impl User {
    pub fn full_name(&self) -> String {
        format!("{} {}", self.first_name, self.last_name)
    }
}
```

In Rust, call `user.full_name()`. A view and a JSON answer only see the fields of the
struct, not its methods. For JSON, add it in an [API resource](resources.md):

```rust
#[resource(User)]
pub struct UserResource;

impl JsonResource for UserResource {
    fn to_array(&self) -> JsonValue {
        json!({ "id": self.id, "name": self.full_name() })
    }
}
```

For a view, pass the value along with the model:

```rust
async fn show(user: User) -> View {
    let name = user.full_name();
    view("users.show", data! { user, name })
}
```

## Mutators

To change a value whenever it is saved, use the [hooks](models.md#hooks) `creating` and
`updating`. They get the data on its way to the database:

```rust
#[model(hooks)]
pub struct User {
    pub id: i64,
    pub first_name: String,
    pub last_name: String,
    pub email: String,
}

fn clean(data: &mut serde_json::Value) {
    if let Some(email) = data["email"].as_str() {
        data["email"] = json!(email.trim().to_lowercase());
    }
}

impl ModelHooks for User {
    async fn creating(data: &mut serde_json::Value, _db: &Db) -> Result<()> {
        clean(data);
        Ok(())
    }

    async fn updating(data: &mut serde_json::Value, _db: &Db) -> Result<()> {
        clean(data);
        Ok(())
    }
}
```

`User::create`, `save` and factories now always store the email in small letters:

```rust
async fn example() -> Result<()> {
    let user = User::create(&json!({
        "first_name": "Maya", "last_name": "Rai", "email": " Maya@Example.com ",
    })).await?;
    assert_eq!(user.email, "maya@example.com");
    Ok(())
}
```

Hooks don't run for updates of many rows at once, `User::query().update(...)`, or for
`db.table("users")`.
