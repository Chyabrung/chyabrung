# Collections

A query for several rows gives you a `Vec`, Rust's normal list. There is nothing new to
learn: everything Rust can do with a list works on your models.

```rust
async fn names() -> Result<Json<Vec<String>>> {
    let users = User::query().where_("active", true).get().await?;      // Vec<User>
    let names = users.iter().map(|user| user.name.clone()).collect();
    Ok(Json(names))
}
```

This page shows what you need most often. In the examples, `users` is a `Vec<User>` and
`posts` is a `Vec<Post>`.

## Going through a list

```rust
for user in &users {
    println!("{}", user.name);
}

for (number, user) in users.iter().enumerate() {
    println!("{}. {}", number + 1, user.name);
}

for group in users.chunks(3) {
    println!("a row of {}", group.len());
}
```

Write `&users` if you still need the list afterwards. `for user in users` uses it up.

## Asking questions

```rust
users.len();                                                // how many
users.is_empty();
users.first();                                              // Option<&User>
users.last();
users.iter().any(|user| user.active);                       // is at least one active?
users.iter().all(|user| user.active);                       // are all active?
users.iter().find(|user| user.email == "ann@example.com");  // Option<&User>
users.iter().filter(|user| user.active).count();
```

## Changing and choosing

```rust
let emails: Vec<&str> = users.iter().map(|user| user.email.as_str()).collect();

let active: Vec<&User> = users.iter().filter(|user| user.active).collect();

let (active, inactive): (Vec<&User>, Vec<&User>) = users.iter().partition(|user| user.active);

let line = emails.join(", ");
```

To get the models themselves instead of references, use `into_iter()`. It uses up the list:

```rust
let active: Vec<User> = users.into_iter().filter(|user| user.active).collect();
```

`filter_map` leaves out what is missing. Here, posts without an author:

```rust
let authors: Vec<&str> = posts.iter()
    .filter_map(|post| post.author.as_ref())
    .map(|author| author.name.as_str())
    .collect();
```

## Sorting

```rust
let mut users = users;
users.sort_by_key(|user| user.age);                         // youngest first
users.sort_by_key(|user| std::cmp::Reverse(user.age));      // oldest first
users.sort_by_key(|user| user.name.to_lowercase());
users.reverse();
```

## Adding up

```rust
let total: i64 = posts.iter().map(|post| post.views).sum();
let most: Option<i64> = posts.iter().map(|post| post.views).max();
let best: Option<&Post> = posts.iter().max_by_key(|post| post.views);
```

## Looking up and grouping

To find models by their id many times, put them in a map:

```rust
use std::collections::HashMap;

let by_id: HashMap<i64, &User> = users.iter().map(|user| (user.id, user)).collect();
let ann = by_id.get(&1);                                    // Option<&&User>
```

To group them:

```rust
use std::collections::BTreeMap;

let mut by_user: BTreeMap<i64, Vec<&Post>> = BTreeMap::new();
for post in &posts {
    by_user.entry(post.user_id).or_default().push(post);
}
```

Every value once:

```rust
use std::collections::BTreeSet;

let roles: BTreeSet<&str> = users.iter().map(|user| user.role.as_str()).collect();
```

## Let the database do the work

A list holds every row in memory. The database counts, sorts and filters much faster, and
sends only the result:

| instead of | write |
|------------|-------|
| `User::all().await?.len()` | `User::query().count().await?` |
| `all().await?` and then `filter` | `User::query().where_("active", true).get().await?` |
| `all().await?` and then `sort_by_key` | `User::query().order_by("age").get().await?` |
| `all().await?` and then the first 10 | `User::query().limit(10).get().await?` |
| a query for each row in a loop | [`with`](relationships.md#loading-relations) |

Use lists for rows you have loaded anyway. For very many rows, use
[chunks](models.md#chunking) or [pages](pagination.md).

## In a view

Views have their own ways to handle a list:

```html
{% for user in users if user.active %}
    <li>{{ loop.index }}. {{ user.name }}</li>
{% else %}
    <li>Nobody is here.</li>
{% endfor %}

<p>{{ users|length }} users</p>
```

See [Views](views.md).
