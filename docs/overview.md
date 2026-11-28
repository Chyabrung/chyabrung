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
            route.get("/", || async { "Hello from Chyabrung 🥁" });
            route.get("/api/users/{id}", show_user);
        })
        .listen("0.0.0.0:2007")
        .await;
}
```

## Fullstack pages with file-based routing

```rust
// app/blog/[slug]/page.rs  →  GET /blog/{slug}   (server-rendered)
use chyabrung::prelude::*;
use chyabrung::ui::prelude::*;

pub async fn page(cx: PageContext) -> Result<impl IntoView> {
    let slug = cx.param("slug").unwrap_or_default().to_string();
    let db: Db = cx.state()?;
    let post: Post = Post::query().where_("slug", slug).first_or_fail().await?;
    cx.title(post.title.clone());
    Ok(view! {
        <article>
            <h1>{post.title}</h1>
            <Counter initial=0 />   // an island: the only part hydrated in the browser
        </article>
    })
}
```

## Server functions

```rust
// src/api.rs  →  one function, callable from the browser, executed on the server
#[server]
pub async fn add_todo(title: String) -> Result<Todo, ServerFnError> {
    let db: chyabrung::db::Db = chyabrung::ui::server_fn::state()?;
    let id = db.table("todos").insert_get_id(&json!({ "title": title })).await?;
    Ok(db.table("todos").find(id).await?)
}
```

## Islands

```rust
use leptos::prelude::*;

#[island]
pub fn Counter(initial: i32) -> impl IntoView {
    let (count, set_count) = signal(initial);
    view! {
        <button on:click=move |_| set_count.update(|c| *c += 1)>"Clicked " {move || count.get()} " times"</button>
    }
}
```

## Next steps

- [Getting started](getting-started.md): build and deploy an app step by step
- [Routing](routing.md) · [Extractors](extractors.md) · [Database](database.md) · [Frontend](frontend.md)
