# Pagination

A list with thousands of rows is slow to load and hard to read. Pagination shows it in
pages of, say, 20 rows.

```rust
#[derive(Deserialize)]
struct Paging { page: Option<u64> }

async fn index(Query(paging): Query<Paging>) -> Result<View> {
    let posts = Post::query().latest().paginate(paging.page.unwrap_or(1), 20).await?;
    Ok(view("posts.index", data! { posts }))
}
```

`paginate(page, per_page)` takes the page number, starting at 1, and how many rows a page
has. `/posts?page=2` now shows rows 21 to 40, and `/posts` shows the first page.

## What you get

`paginate` gives a `Page<Post>`:

| field | |
|-------|---|
| `data` | the rows of this page |
| `total` | the number of rows on all pages together |
| `per_page` | rows per page |
| `current_page` | the number of this page |
| `last_page` | the number of the last page, at least 1 |

In Rust, `page.has_more()` tells whether there is a next page, and
`page.map(|post| ...)` changes every row and keeps the numbers.

- A page after the last one is empty. It is not an error.
- Page 0 counts as page 1.
- A page has 1000 rows at most, whatever number you ask for.
- `paginate` chooses the limit and offset itself. A `.limit(..)` or `.offset(..)` on the same query is
  an error.

It works on every query, with conditions and [relations](relationships.md):

```rust
async fn published(Query(paging): Query<Paging>) -> Result<Json<Page<Post>>> {
    let page = Post::query()
        .where_("published", true)
        .with(&["author"])
        .latest()
        .paginate(paging.page.unwrap_or(1), 20)
        .await?;
    Ok(Json(page))
}
```

And without a model:

```rust
async fn names(db: Db) -> Result<Json<Page<serde_json::Value>>> {
    let page = db.table("posts").select(&["id", "title"]).order_by("id").paginate(1, 20).await?;
    Ok(Json(page))
}
```

## The order of the rows

On a model, `paginate` puts the `id` at the end of your order. So posts made in the same second
stay in one place, and every row is on one page.

Without a model, Chyabrung does not know the key of the table. Always add it yourself. Otherwise the
database may give equal rows in another order each time, and a row can show up on two pages or on
none:

```rust
async fn names(db: Db) -> Result<Json<Page<serde_json::Value>>> {
    Ok(Json(db.table("posts").order_by_desc("created_at").order_by_desc("id").paginate(1, 20).await?))
}
```

## Page links in a view

```html
{% for post in posts.data %}
    <h2>{{ post.title }}</h2>
{% else %}
    <p>No posts yet.</p>
{% endfor %}

{% if posts.last_page > 1 %}
    <nav aria-label="Pages">
        {% if posts.current_page > 1 %}
            <a href="{{ page_url([posts.current_page - 1, posts.last_page]|min) }}">Previous</a>
        {% endif %}
        Page {{ posts.current_page }} of {{ posts.last_page }}
        {% if posts.current_page < posts.last_page %}
            <a href="{{ page_url(posts.current_page + 1) }}">Next</a>
        {% endif %}
    </nav>
{% endif %}
```

`page_url(2)` is the address of this page with another page number. It keeps the rest of the
address, so a search such as `?q=drum` stays when the visitor goes to the next page. The `min` is for
visitors who open a page after the last one: "Previous" then goes to the last page.

Links to the pages around this one:

```html
{% set here = [posts.current_page, posts.last_page]|min %}
{% for number in range([here - 2, 1]|max, [here + 2, posts.last_page]|min + 1) %}
    <a href="{{ page_url(number) }}" {% if number == posts.current_page %}aria-current="page"{% endif %}>{{ number }}</a>
{% endfor %}
```

With the [ready-made components](interactive.md#components), one line does it:

```html
{{ ui.pagination(posts) }}
```

### Without loading the whole page

Put the list and the links in an element with an `id`, and name it in `data-update`. Only that
element changes:

```html
<div id="posts" data-update="#posts">
    <!-- the list and the page links -->
</div>
```

### Load more

A link with `data-append` adds the next page below the list. With `data-load`, that happens
by itself when the visitor scrolls down:

```html
<ul id="posts">
    {% for post in posts.data %}<li>{{ post.title }}</li>{% endfor %}
</ul>

{% if posts.current_page < posts.last_page %}
    <a href="{{ page_url(posts.current_page + 1) }}" data-append="#posts" data-load>Load more</a>
{% endif %}
```

See [Infinite scroll](interactive.md#infinite-scroll).

## In a JSON API

Return the page as it is:

```rust
async fn index(Query(paging): Query<Paging>) -> Result<Json<Page<Post>>> {
    Ok(Json(Post::query().latest().paginate(paging.page.unwrap_or(1), 20).await?))
}
```

```json
{ "data": [{ "id": 1, "title": "Hello" }], "total": 41, "per_page": 20, "current_page": 1, "last_page": 3 }
```

An [API resource](resources.md) chooses which fields are sent, and adds links to the other
pages:

```rust
async fn index(Query(paging): Query<Paging>) -> Result<ResourceCollection<PostResource>> {
    let page = Post::query().latest().paginate(paging.page.unwrap_or(1), 20).await?;
    Ok(PostResource::collection(page))
}
```

```json
{
  "data": [{ "id": 1, "title": "Hello" }],
  "links": { "first": "?page=1&per_page=20", "last": "?page=3&per_page=20", "prev": null, "next": "?page=2&per_page=20" },
  "meta": { "current_page": 1, "from": 1, "last_page": 3, "per_page": 20, "to": 20, "total": 41 }
}
```

The links keep the rest of the address, so a search such as `?q=drum` stays when a client
follows them.

### Let the client choose the size

```rust
#[derive(Deserialize)]
struct Paging { page: Option<u64>, per_page: Option<u64> }

async fn index(Query(paging): Query<Paging>) -> Result<Json<Page<Post>>> {
    let per_page = paging.per_page.unwrap_or(20).min(100);       // 100 at most
    Ok(Json(Post::query().latest().paginate(paging.page.unwrap_or(1), per_page).await?))
}
```

## On a live page

On a [live page](live.md), keep the page number in a field and change it in an action:

```rust
#[live]
pub struct PostList {
    page: u64,
}

#[live]
impl PostList {
    async fn go(&mut self, page: u64) -> Result<()> {
        self.page = page;
        Ok(())
    }

    async fn render(&self) -> Result<View> {
        let posts = Post::query().latest().paginate(self.page, 20).await?;
        Ok(view("live.post_list", data! { posts }))
    }
}
```

```html
{% extends "layouts.app" %}

{% block content %}
    {% for post in posts.data %}<p chy:key="{{ post.id }}">{{ post.title }}</p>{% endfor %}

    {% if posts.current_page < posts.last_page %}
        <button chy:click="go({{ posts.current_page + 1 }})">Next</button>
    {% endif %}
{% endblock %}
```

## Very large tables

`paginate` runs two queries: one counts all rows, one reads the page. The database also
walks past all rows before the page, so page 5000 is slower than page 1. For most
lists you never notice.

For a table with millions of rows, or a list that gets new rows all the time, ask for the
rows after the last one the visitor has seen:

```rust
#[derive(Deserialize)]
struct Feed { before: Option<i64> }

async fn feed(Query(feed): Query<Feed>) -> Result<Json<Vec<Post>>> {
    let mut posts = Post::query().order_by_desc("id").limit(20);
    if let Some(id) = feed.before {
        posts = posts.where_op("id", "<", id);
    }
    Ok(Json(posts.get().await?))
}
```

The first request is `/feed`. The next one sends the `id` of the last post:
`/feed?before=981`. Every step is as fast as the first, and new posts don't move the others.
The price: there are no page numbers and no total.

To go through all rows in your own code, use [`chunk`](models.md#chunking) instead.
