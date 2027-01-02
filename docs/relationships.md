# Relationships

A user has many posts, and a post belongs to a user. Write such relations in your
[models](models.md), and Chyabrung finds the rows that belong together.

## Defining relations

A relation is a field with the relation's name on top. Use `Vec<...>` for
many and `Option<...>` for one:

```rust
#[model]
pub struct User {
    pub id: i64,
    pub name: String,

    #[has_many]
    pub posts: Vec<Post>,
    #[has_one]
    pub profile: Option<Profile>,
    #[belongs_to_many]
    pub roles: Vec<Role>,
}

#[model]
pub struct Post {
    pub id: i64,
    pub user_id: i64,
    pub title: String,

    #[belongs_to]
    pub author: Option<User>,
    #[morph_many(name = "commentable")]
    pub comments: Vec<Comment>,
}
```

| relation | means | for example |
|----------|-------|-------------|
| `#[has_one]` | one row there points here | a user has one profile |
| `#[has_many]` | many rows there point here | a user has many posts |
| `#[belongs_to]` | this row points there | a post belongs to a user |
| `#[belongs_to_many]` | many on both sides, with a table in between | users have many roles |
| `#[morph_one]`, `#[morph_many]` | like `has_one` and `has_many`, for rows that can belong to several models | posts and videos have comments |

Each relation can be used two ways: as a query, and as a field.

## As a query

As a method, a relation is a query you can keep building on:

```rust
let posts = user.posts().get().await?;
let drafts = user.posts().where_("published", false).latest().get().await?;
let author = post.author().first().await?;              // Option<User>
let roles = user.roles().count().await?;

let comment = post.comments().create(&json!({ "body": "Nice!" })).await?;   // fills commentable_type / _id
let post = user.posts().create(&input).await?;          // fills user_id
let role = user.roles().create(&input).await?;          // also links the new role to the user
```

## Loading relations

As a field, it is filled when you ask for it with `with`. Every relation
is loaded with one query, however many rows there are:

```rust
let posts = Post::with(&["author", "comments"]).latest().get().await?;
for post in &posts {
    println!("{} by {:?}", post.title, post.author.as_ref().map(|u| &u.name));
}

let users = User::with(&["posts.comments", "roles"]).get().await?;    // nested: posts and their comments
let user = User::with(&["profile"]).find(1).await?;
```

Fields that were not loaded stay empty (`Vec::new()` or `None`).

### On models you already have

`load` fills relations later, on one model or on a whole list. A list also takes one query for
each relation:

```rust
let mut post = Post::find(1).await?;
post.load(&["author", "comments.author"]).await?;

let mut posts = Post::query().latest().get().await?;
posts.load(&["author", "comments"]).await?;
```

`load_missing` leaves relations alone that are already filled, and asks only for the empty ones:

```rust
posts.load_missing(&["author", "comments.author"]).await?;
```

An empty relation looks the same as one that was never loaded, so it is asked for again.

### Only some rows

`with_query` loads the rows you choose. Inside it, write a query on the relation:

```rust
let users = User::query()
    .with_query("posts", |q| q.where_("published", true).latest())
    .get()
    .await?;
```

A `limit` counts for each parent. This loads the three newest comments of every post, still
with one query:

```rust
let posts = Post::query()
    .with_query("comments", |q| q.latest().limit(3))
    .get()
    .await?;
```

On a `#[has_one]` field, the sort order picks the row:

```rust
#[has_one]
pub newest_post: Option<Box<Post>>,

let users = User::query().with_query("newest_post", |q| q.latest()).get().await?;
```

(`Box` is needed when two models hold each other as a single value, like `User` and `Post`
with its `author`. The compiler tells you.)

It works for nested relations too, and next to `with`. On models you already have, use `load_query`:

```rust
User::with(&["posts", "roles"]).with_query("posts.comments", |q| q.latest().limit(3)).get().await?;

posts.load_query("comments", |q| q.where_("approved", true)).await?;
```

In a many-to-many relation, plain names are columns of the related table. Write the pivot table
in front of its own columns: `q.where_("role_user.active", true)`.

### Only some columns

`select` leaves out columns you do not need, like a long text. The keys that link the rows are
added for you:

```rust
Post::query().with_query("comments", |q| q.select(&["id", "body"])).get().await?;
```

The fields you leave out must be an `Option` or have `#[serde(default)]`; otherwise you get an
error that names the field. Do not `save()` such a model: it would store the empty fields.

### Mistakes

A relation name with a typo fails with a hint: ``"`posts` has no relation
`auther`; did you mean `author`?"``.

## Many to many

Many-to-many relations link and unlink rows in the pivot table:

```rust
user.roles().attach(editor.id).await?;        // add a role_user row (once)
user.roles().detach(editor.id).await?;        // remove it; the role stays
user.roles().sync([1, 2]).await?;             // exactly roles 1 and 2, or no change if it fails
user.roles().detach_all().await?;
```

Give the pivot table a primary key over both columns. Then two requests that attach the same
role at the same moment still make one link:

```rust
schema.create("role_user", |table| {
    table.foreign_id("user_id").constrained().cascade_on_delete();
    table.foreign_id("role_id").constrained().cascade_on_delete();
    table.primary(&["user_id", "role_id"]);
});
```

## Column names

The column names follow from the names in the struct:

| relation | the columns it uses | change them with |
|----------|---------------------|------------------|
| `#[has_many]`, `#[has_one]` on `User` | `posts.user_id` → `users.id` | `foreign_key`, `local_key` |
| `#[belongs_to] author: Option<User>` | `posts.author_id`, or else `posts.user_id` → `users.id` | `foreign_key`, `owner_key` |
| `#[belongs_to_many] roles: Vec<Role>` on `User` | pivot table `role_user` with `user_id` and `role_id` | `pivot`, `foreign_pivot_key`, `related_pivot_key`, `local_key` |
| `#[morph_many(name = "commentable")]` | `comments.commentable_id` and `comments.commentable_type` | `name`, `local_key` |

```rust
#[has_many(foreign_key = "writer_id")]
pub posts: Vec<Post>,

#[belongs_to_many(pivot = "memberships")]
pub teams: Vec<Team>,
```

## Counting and filtering

```rust
pub struct User {
    // ...
    #[has_many]
    pub posts: Vec<Post>,
    pub posts_count: Option<i64>,     // filled by with_count, not a column
}

let users = User::query().with_count(&["posts"]).get().await?;       // users[0].posts_count
let authors = User::query().where_has("posts", |q| q.where_("published", true)).get().await?;
let lurkers = User::query().doesnt_have("posts").get().await?;
let with_roles = User::query().has("roles").count().await?;
```

The same works for totals, without loading the rows. Add a field named after the relation, the
total and the column:

```rust
pub struct Customer {
    // ...
    #[has_many]
    pub orders: Vec<Order>,
    pub orders_sum_total: Option<f64>,
    pub orders_max_total: Option<f64>,
    pub orders_exists: Option<bool>,
}

let customers = Customer::query()
    .with_sum("orders", "total")
    .with_max("orders", "total")
    .with_exists(&["orders"])
    .get()
    .await?;
```

| method | fills | without rows |
|--------|-------|--------------|
| `with_count(&["orders"])` | `orders_count` | `0` |
| `with_exists(&["orders"])` | `orders_exists` | `false` |
| `with_sum("orders", "total")` | `orders_sum_total` | `0` |
| `with_avg("orders", "total")` | `orders_avg_total` | `None` |
| `with_min("orders", "total")` | `orders_min_total` | `None` |
| `with_max("orders", "total")` | `orders_max_total` | `None` |

For money in a `decimal` column, use `Option<String>` for the sum: an `f64` rounds large totals.

| method | which rows |
|--------|------------|
| `has("posts")` | with at least one post |
| `doesnt_have("posts")` | without posts |
| `where_has("posts", \|q\| ...)` | with a post that matches |
| `or_where_has("posts", \|q\| ...)` | the same, joined with `OR` |
| `where_doesnt_have("posts", \|q\| ...)` | without a post that matches |

## Polymorphic relations

A comment can belong to a post or to a video. `#[morph_many]` on both, as in the first example,
gives them comments from one table.

From a comment back to what it belongs to, add a field for each model it can be:

```rust
#[model]
pub struct Comment {
    pub id: i64,
    pub commentable_type: String,
    pub commentable_id: i64,
    pub body: String,

    #[morph_to(name = "commentable")]
    pub post: Option<Post>,
    #[morph_to(name = "commentable")]
    pub video: Option<Video>,
}

let comments = Comment::with(&["post.author", "video"]).get().await?;    // one query per relation
for comment in &comments {
    match (&comment.post, &comment.video) {
        (Some(post), _) => println!("on the post {}", post.title),
        (_, Some(video)) => println!("on the video {}", video.title),
        _ => println!("on something that is gone"),
    }
}
```

These are normal relations: `comment.post()` is a query, and
`Comment::query().where_has("post", |q| ...)` filters by it.

For one comment, you can also ask without such fields. Put `#[morph_to]` on the
`<name>_type` field:

```rust
#[model]
pub struct Comment {
    pub id: i64,
    #[morph_to]
    pub commentable_type: String,
    pub commentable_id: i64,
    pub body: String,
}

let post: Option<Post> = comment.commentable::<Post>().await?;   // None when it belongs to something else
```

Polymorphic `*_type` columns store the model's `MORPH_NAME`, which is its
table name unless you set `morph_name`.
