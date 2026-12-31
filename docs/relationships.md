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

Fields that were not loaded stay empty (`Vec::new()` or `None`). To load
them on a model you already have, use `load`:

```rust
let mut post = Post::find(1).await?;
post.load(&["author", "comments.author"]).await?;
```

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

From a polymorphic child back to its parent, put `#[morph_to]` on the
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
