# Chyabrung at a glance

A quick tour of what Chyabrung code looks like. The guides linked at the end cover each topic in depth.

## A JSON API in a few lines

```rust
use chyabrung::prelude::*;

#[derive(Serialize, Deserialize)]
struct User { id: i64, name: String }

async fn show_user(db: Db, Path(id): Path<i64>) -> Result<Json<User>> {
    let user = db.table("users").find(id).await?;   // missing row → structured 404 JSON
    Ok(Json(user))
}

#[tokio::main]
async fn main() {
    App::new()
        .state(Db::connect_env().await)
        .middleware(logger())
        .routes(|route| {
            route.get("/", || async { "Hello from Chyabrung" });
            route.get("/api/users/{id}", show_user);
        })
        .listen("0.0.0.0:2007")
        .await;
}
```

## HTML pages

```rust
async fn index() -> Result<View> {
    let posts = Post::query().latest().get().await?;
    Ok(view("posts.index", data! { posts }))
}
```

```html
<!-- views/posts/index.chy.rs -->
{% extends "layouts.app" %}

{% block content %}
    {% for post in posts %}
        <a href="/posts/{{ post.id }}">{{ post.title }}</a>
    {% endfor %}
{% endblock %}
```

## Rust in the browser

```html
<button id="plus">+</button> <span id="count">0</span>

<script lang="rust">
    let mut count = 0;
    find("#plus").on_click(move || {
        count += 1;
        find("#count").set_text(count);
    });
</script>
```

## Buttons that call Rust

On a [live page](live.md), a button runs a function on the server and the page updates
without a reload:

```rust
#[live]
pub struct Counter { count: i64 }

#[live]
impl Counter {
    async fn add(&mut self) {
        self.count += 1;
    }

    async fn render(&self) -> View {
        view("live.counter", ())
    }
}
```

```html
<button chy:click="add">+</button> {{ count }}
```

## React where you want it

A [React component](react.md) in `views/react/` goes into any view:

```html
{{ react("Chart", sales=sales) }}
```

## Tasks that run by themselves

```rust
schedule.call(delete_old_drafts).daily();
```

See [Scheduling](scheduling.md).

## Next steps

- [Getting started](getting-started.md): build and deploy an app step by step
- [Routing](routing.md) · [Extractors](extractors.md) · [Database](database.md) · [Views](views.md) · [Choosing a frontend](frontend.md)
