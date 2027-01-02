# API resources

A resource decides exactly how a model looks in your API's JSON output. The
database can change without breaking clients, computed fields have a home,
and private columns (like a password hash) are never sent by accident.

Resources live in `src/responses/`, next to `src/requests/`: requests describe
what comes **in**, responses what goes **out**.

## Defining a resource

```rust
// src/responses/post_resource.rs
use super::UserResource;
use crate::models::Post;
use chyabrung::prelude::*;

#[resource(Post)]
pub struct PostResource;

impl JsonResource for PostResource {
    fn to_array(&self) -> JsonValue {
        json!({
            "id": self.id,                                      // `self` reads the Post's fields
            "title": self.title,
            "excerpt": self.body.limit(120),                    // computed, not a column
            "author": UserResource::when_loaded(&self.author),  // left out unless loaded
            "body": when(self.published, &self.body),           // left out unless published
        })
    }
}
```

`#[resource(Post)]` connects the resource to its model, and `to_array`
returns the JSON for one item. Create one with `chy make:response Post`
(the model comes first: `chy make:model Post -m`).

## Returning resources

| In a handler | Response |
|---|---|
| `PostResource::make(post)` | `200` `{"data": {...}}` |
| `PostResource::make(post).created()` | `201` `{"data": {...}}` |
| `PostResource::collection(posts)` (a `Vec`) | `200` `{"data": [...]}` |
| `PostResource::collection(page)` (from `.paginate()`) | `200` `{"data": [...], "links": {...}, "meta": {...}}` |
| `.additional(json!({ "meta": { "version": 2 } }))` | extra top-level fields next to `data` |
| `.status(StatusCode::ACCEPTED)` | any status |
| `.without_wrapping()` | the JSON without the `data` wrapper |

```rust
#[derive(Deserialize)]
struct Paging { page: Option<u64> }

#[controller]
impl PostController {
    async fn index(Query(paging): Query<Paging>) -> Result<ResourceCollection<PostResource>> {
        let page = Post::query().with(&["author"]).latest().paginate(paging.page.unwrap_or(1), 10).await?;
        Ok(PostResource::collection(page))
    }

    async fn show(post: Post) -> Resource<PostResource> {
        PostResource::make(post)
    }
}
```

A paginated collection looks like this:

```json
{
  "data": [{ "id": 1, "title": "Hello world", "author": { "id": 1, "name": "Ann" } }],
  "links": { "first": "?page=1&per_page=10", "last": "?page=3&per_page=10", "prev": null, "next": "?page=2&per_page=10" },
  "meta": { "current_page": 1, "from": 1, "last_page": 3, "per_page": 10, "to": 10, "total": 25 }
}
```

The `links` are relative to the current URL, so clients can follow them directly.
They keep the rest of the query, such as `?q=drum`.

## Optional fields

| Helper | Meaning |
|---|---|
| `when(condition, value)` | the field only when `condition` is true |
| `merge_when(condition, json!({ ... }))` | several fields at once when `condition` is true (the key you put it under is ignored) |
| `merge(json!({ ... }))` | several fields, always |
| `OtherResource::when_loaded(&self.relation)` | a related model only when it was eager-loaded with `.with(&["relation"])` |

```rust
json!({
    "id": self.id,
    "name": self.name,
    "_private": merge_when(self.is_admin(), json!({ "email": self.email, "last_login": self.last_login })),
})
```

## Nesting

Resources nest inside each other's `json!`: a single related model with
`UserResource::make(user)` or `when_loaded(&self.author)`, and a list with
`CommentResource::collection(self.comments.clone())`. Nested resources are
never wrapped in `data`; only the top-level response is.

## API docs

Handlers that return resources show up in `/docs` with the `data` (and, for
collections, `links` and `meta`) structure. To document every field of an
item, override `schema` in the `impl JsonResource` block.

## Errors

Errors keep their own format (`{"error": {"status": 404, ...}}`), so you never
need a resource for them.
