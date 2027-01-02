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

Now it is never in any JSON, whatever you return. `edit()` and `save()` still store it:

```rust
async fn change_password(mut account: Account, hash: String) -> Result<()> {
    account.edit(|account| {
        account.password_hash = hash;
        Ok(())
    })
    .await
}
```

A model you turn into JSON and back, for example to keep it in the [cache](cache.md), has
lost its hidden fields. Read it again with `account.refresh().await?` before you change
and save it.

## Other names and formats

A field name of a model is also the name of its column. `#[serde(rename = "type")]` changes both,
for a column like `type` that you want to call something else in Rust. To change only the JSON, write
`#[serde(rename(serialize = "firstName"))]` on the field, or
`#[serde(rename_all(serialize = "camelCase"))]` on the model.

For other formats, such as a date written another way, or other fields for other visitors, use a
resource:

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
