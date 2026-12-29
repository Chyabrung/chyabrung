# Authorization

[Authentication](auth.md) tells you who the user is. Authorization decides
what they may do: only the author may edit a post, only paying teams may add
a project. In Chyabrung these rules live in **policies**. Enable the `auth`
feature, and a database for policies on models.

## Writing a policy

A policy is a struct named after a model. Each function answers one question:

```rust
use crate::models::{Post, User};
use chyabrung::prelude::*;

pub struct PostPolicy;

#[policy]
impl PostPolicy {
    pub fn create(user: &User) -> bool {
        user.role != "guest"
    }

    pub fn update(user: &User, post: &Post) -> bool {
        user.id == post.user_id
    }
}
```

The first argument is the user, then the records the rule is about. Name the
functions as you like; `view_any`, `view`, `create`, `update` and `delete`
are common.

`chy make:policy Post` writes this file to `src/policies/post.rs`. When the
model has a `user_id: i64` column, `update` and `delete` allow its owner;
otherwise they deny everyone until you write the rule.

Every function in the `#[policy]` block is a rule. Put helpers in a second,
plain `impl PostPolicy { ... }` block.

## Checking

```rust
async fn update(user: Auth<User>, mut post: Post, input: PostRequest) -> Result<Post> {
    user.authorize(PostPolicy::update, &post).await?;      // stops here with 403 when denied
    post.title = input.title;
    post.save().await?;
    Ok(post)
}

if user.can(PostPolicy::create, ()).await? { /* ... */ }   // true or false
```

`Auth<User>` is the logged-in user, loaded as your `User` model. Nobody
logged in, or a deleted account, gets `401`.

Pass `()` when the rule needs no record, and a tuple when it needs several:

```rust
pub fn move_to(user: &User, post: &Post, category: &Category) -> bool { ... }

user.authorize(PostPolicy::move_to, (&post, &category)).await?;
```

A misspelled function or the wrong kind of record does not compile.

## Messages and other statuses

Return `Access` instead of `bool` to say more:

```rust
pub fn update(user: &User, post: &Post) -> Access {
    if user.id == post.user_id {
        Access::allow()
    } else {
        Access::deny("You do not own this post.")
    }
}
```

| answer | response |
|--------|----------|
| `true`, `Access::allow()` | continues |
| `false` | `403` "This action is unauthorized." |
| `Access::deny("...")` | `403` with your message |
| `Access::deny_as_not_found()` | `404`, so nobody learns the record exists |
| `Access::deny_with_status(402)` | that status |

## Guests

A rule with `user: &User` denies visitors who are not logged in. To answer for
them too, take `Option<&User>`:

```rust
pub fn view(user: Option<&User>, post: &Post) -> bool {
    post.published || user.is_some_and(|user| user.id == post.user_id)
}
```

In handlers that guests can open, take `Option<Auth<User>>`. It has the same
`authorize` and `can`:

```rust
async fn show(user: Option<Auth<User>>, post: Post) -> Result<Post> {
    user.authorize(PostPolicy::view, &post).await?;
    Ok(post)
}
```

A denied guest gets `403`. Middleware can ask the request itself:
`req.authorize(PostPolicy::create, ()).await`.

## Letting admins do everything

`before` runs ahead of every rule in the policy:

```rust
fn before(user: &User) -> Option<bool> {
    (user.role == "admin").then_some(true)
}
```

`Some(true)` allows, `Some(false)` denies, and `None` asks the rule. Add
`ability: &str` to make exceptions:

```rust
fn before(user: &User, ability: &str) -> Option<bool> {
    (user.role == "admin" && ability != "force_delete").then_some(true)
}
```

`before` is skipped for guests.

## Rules that use the database

Rules can be `async` and return a `Result`:

```rust
pub async fn delete(user: &User, post: &Post) -> Result<Access> {
    if post.comments().exists().await? {
        return Ok(Access::deny("Posts with comments cannot be deleted."));
    }
    Ok((user.id == post.user_id).into())
}
```

An `Err` is a failed check, not a denial: the request ends with that error.

## Authorizing an input type

An input type can check a policy itself:

```rust
#[derive(Deserialize, Validate)]
#[validate(authorize(PostPolicy::update, route("post")))]
pub struct UpdatePost {
    #[validate(required)]
    pub title: String,
}

route.put("/posts/{post}", PostController::update);
```

`route("post")` is the record named by `{post}` in the URL. Plain `route`
finds it like a `post: Post` argument does (`{post}`, else `{id}`). List
several in the order the rule takes them, or none for rules without a record:
`#[validate(authorize(PostPolicy::create))]`.

The check runs before validation, so someone who may not edit the post gets
the `403` and never sees the validation messages. It runs when the type is a
handler argument, not when you call `input.validate()` yourself.

## Roles and permissions in policies

A policy can also check the `Identity` instead of a model. It holds the
[roles and permissions](auth.md#guards-roles-and-permissions) and needs no
query. Take plain `Auth` in the handler:

```rust
#[policy]
impl PostPolicy {
    pub fn update(user: &Identity, post: &Post) -> bool {
        user.id == post.user_id.to_string() || user.has_permission("posts.update")
    }
}

async fn update(user: Auth, post: Post) -> Result<Post> {
    user.authorize(PostPolicy::update, &post).await?;
    Ok(post)
}
```

## Checking something other than a user

```rust
impl Authorizable for Team {}      // not needed when Team is a #[model]

#[policy]
impl ProjectPolicy {
    pub fn create(team: &Team) -> bool {
        team.projects < team.limit
    }
}

team.authorize(ProjectPolicy::create, ()).await?;
```

All functions of one policy check the same type.

## In views

Ask in the handler, then show only what the visitor may use:

```rust
async fn show(user: Option<Auth<User>>, post: Post) -> Result<View> {
    user.authorize(PostPolicy::view, &post).await?;
    let can_edit = user.can(PostPolicy::update, &post).await?;
    Ok(view("posts.show", data! { post, can_edit }))
}
```

```html
{% if can_edit %}<a href="/posts/{{ post.id }}/edit">Edit</a>{% endif %}
```

Hiding a button protects nothing: the handler behind it must call
`authorize` too.

## Testing

Policy functions are plain functions, and `before` runs here as well:

```rust
assert!(PostPolicy::update(&author, &post));
assert!(!PostPolicy::update(&stranger, &post));
```

Or test the whole request:

```rust
c.put("/posts/1")
    .acting_as(Identity::new(stranger.id.to_string()))
    .json(&json!({ "title": "Mine now" }))
    .send()
    .await
    .assert_forbidden()
    .assert_json_path("error.message", "You do not own this post.");
```
