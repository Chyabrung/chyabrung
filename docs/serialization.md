# Serialization

Serialization turns your models into JSON, for an API, a script on the page or a file.
Every `#[model]` can do it, with nothing to set up.

## Returning models

Return a model or a list from a handler, and the visitor gets JSON:

```rust
async fn show(user: User) -> User {
    user
}

async fn index() -> Result<Json<Vec<User>>> {
    Ok(Json(User::all().await?))
}
```

```json
{ "id": 1, "name": "Ann", "email": "ann@example.com", "created_at": "2024-05-01T10:00:00Z", "posts": [] }
```

Every field of the struct is sent, relations too. A [relation](relationships.md) you didn't
load is empty: `[]` or `null`. Load it first with `with`:

```rust
async fn index() -> Result<Json<Vec<User>>> {
    Ok(Json(User::with(&["posts"]).get().await?))
}
```

**Every field is sent, so also the private ones.** For anything a visitor can
reach, use an [API resource](resources.md): it sends only the fields you list. The rest of
this page is for JSON inside your own code.

## In your own code

```rust
fn examples(user: &User) -> Result<()> {
    let value = json!(user);                              // serde_json::Value
    let name = value["name"].as_str();

    let text = serde_json::to_string(user)?;              // {"id":1,"name":"Ann",...}
    let pretty = serde_json::to_string_pretty(user)?;     // on several lines

    let back: User = serde_json::from_str(&text)?;        // and back to a User
    Ok(())
}
```

`json!` also puts models inside other data:

```rust
async fn stats() -> Result<Json<serde_json::Value>> {
    let newest = User::query().latest().first().await?;
    Ok(Json(json!({ "users": User::query().count().await?, "newest": newest })))
}
```

## Fields nobody may see

The safe way is an [API resource](resources.md), which leaves out everything you don't
name:

```rust
#[resource(User)]
pub struct UserResource;

impl JsonResource for UserResource {
    fn to_array(&self) -> JsonValue {
        json!({ "id": self.id, "name": self.name })
    }
}

async fn show(user: User) -> Resource<UserResource> {
    UserResource::make(user)
}
```

You can also hide a field everywhere, with `#[serde(skip_serializing, default)]`:

```rust
#[model]
pub struct Account {
    pub id: i64,
    pub email: String,
    #[serde(skip_serializing, default)]
    pub password_hash: String,
}
```

Now it is never in any JSON, whatever you return. But models are saved the same
way as they are sent, so `save()` and [factories](factories.md) leave the field out as well.
`create` works, because there you give the data yourself. To change the column later,
update it with a query:

```rust
async fn change_password(account: &Account, hash: String) -> Result<()> {
    Account::query().where_("id", account.id).update(&json!({ "password_hash": hash })).await?;
    Ok(())
}
```

## Other names and formats

A model's field names are its column names, so don't rename them with
`#[serde(rename)]`: the model would no longer find its column. The same goes for formats, such
as a date written another way. Give the JSON its own names and formats in a resource:

```rust
#[resource(User)]
pub struct ProfileResource;

impl JsonResource for ProfileResource {
    fn to_array(&self) -> JsonValue {
        json!({
            "fullName": self.name,
            "memberSince": self.created_at.as_ref().map(|t| t.format("%d %b %Y").to_string()),
        })
    }
}
```

Dates are sent as `2024-05-01T10:00:00Z` (`Timestamp`) and `2024-05-01` (`Date`), which
every language can read.

## JSON for a script on the page

In a view, `tojson` writes a value so that it is safe inside a script:

```html
<script type="application/json" id="user">{{ user|tojson }}</script>
```

Visitors can read the page's source, so the same rule holds: pass only what they may see.
For [React components](react.md), props are turned into JSON for you.
