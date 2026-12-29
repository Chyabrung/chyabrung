# Frontend

Run `chy add ui` in your app. It enables the `ui` feature and adds
`leptos = { version = "0.8", features = ["ssr", "islands"] }` to your `Cargo.toml`
(Leptos's `view!` macro needs the crate under its own name).

The Chyabrung frontend renders **every page on the server**. Interactive
parts are **islands**: components that hydrate in the browser and react
with signals. You get fast first loads, SEO-friendly HTML and Rust for both
server and client code.

## File-based routing

```
app/
├── layout.rs              wraps every page
├── page.rs                /
├── not_found.rs           404 page
├── error.rs               shown when a page returns Err
├── about/page.rs          /about
├── blog/
│   ├── layout.rs          wraps /blog/*
│   ├── loading.rs         streamed while /blog/* pages load
│   ├── page.rs            /blog
│   └── [slug]/page.rs     /blog/{slug}
├── docs/[...path]/page.rs /docs/{*path}
├── (marketing)/pricing/page.rs   /pricing  (route group: not part of the URL)
└── _components/...        private folder, never routed
```

Generate the routes with one macro:

```rust
// src/lib.rs (or main.rs)
mod routes {
    chyabrung::ui::file_routes!();          // scans ./app; file_routes!("web/app") for another dir
}

App::new()
    .static_files("/assets", "public")
    .pages(routes::pages().document(Document::new().title("Shop").title_template("%s · Shop")))
```

`chy make:page blog/[slug]` creates a page file. `file_routes!` lists the
pages at compile time, so `build.rs` must tell cargo to watch `app/`
(`chy make:page` and the templates set this up):

```rust
fn main() {
    println!("cargo:rerun-if-changed=app");
}
```

## Pages

```rust
// app/about/page.rs — synchronous
use chyabrung::ui::prelude::*;

pub fn page(cx: PageContext) -> impl IntoView {
    cx.title("About");
    cx.meta_tag("description", "Who we are");
    view! { <h1 class="text-3xl font-bold">"About"</h1> }
}
```

```rust
// app/blog/[slug]/page.rs — async with data
use chyabrung::prelude::*;
use chyabrung::ui::prelude::*;

pub async fn page(cx: PageContext) -> Result<impl IntoView> {
    let slug = cx.param("slug").unwrap_or_default().to_string();
    let db: Db = cx.state()?;
    let post: Post = Post::query().where_("slug", slug).first_or_fail().await?;   // 404 → error.rs
    cx.title(post.title.clone());
    Ok(view! { <article><h1>{post.title}</h1><div>{post.body}</div></article> })
}

// Optional: pre-render these params during static export.
pub fn static_params() -> Vec<Vec<(&'static str, String)>> {
    vec![vec![("slug", "hello-world".into())]]
}
```

`PageContext` gives you `param`, `params::<T>()`, `query::<T>()`,
`state::<T>()`, `extension::<T>()` (e.g. `Session`, `CsrfToken`,
`Identity`), `extract::<T>()` for any extractor, `form()`, `headers()`, `title`,
`meta_tag` and `status`.

## Navigation without page reloads

Links and forms work like in a single-page app, with nothing to set up. A
small script fetches the next page and replaces only the part that changed.
Layouts shared by both pages stay as they are, and so do the islands in them.
Every page is still a normal server-rendered page, so it also works without
JavaScript.

- `data-reload` on a link, a form or anything around them does a normal page
  load instead: `<a href="/report" data-reload>`.
- `Document::new().navigation(false)` turns it off for the whole app.
- `<html>` has a `data-loading` attribute while a page loads, for a progress bar.
- Scripts that set up elements should run on the `chy:load` event of
  `document`, which fires after the first page and every later one.

## Forms

```rust
// app/posts/new/page.rs
pub fn page(cx: PageContext) -> impl IntoView {
    let form = cx.form();
    view! {
        <form method="post" action="/posts">
            {form.csrf()}
            <input name="title" value=form.old("title") />
            <p class="text-red-700">{form.error("title")}</p>
            <button>"Publish"</button>
        </form>
    }
}
```

```rust
#[derive(Deserialize, Validate)]
struct NewPost {
    #[validate(required, max = 200)]
    title: String,
}

async fn create_post(input: NewPost) -> Result<Redirect> {
    let post = Post::create(&json!({ "title": input.title })).await?;
    Ok(Redirect::to(format!("/posts/{}", post.id)))
}
```

When the input is invalid, the browser goes back to the form, which shows
the messages and what was typed. This needs `sessions(key)` and, for the
token, `csrf()`. API clients get the `422` JSON as usual. For edit forms use
`form.old_or("title", &post.title)`. Passwords are never filled in again,
and without JavaScript neither are values too long for the session cookie.

## Layouts, loading and errors

```rust
// app/layout.rs
pub fn layout(children: AnyView) -> impl IntoView {
    view! { <nav>...</nav><main>{children}</main> }
}

// app/blog/loading.rs
pub fn loading() -> impl IntoView { view! { <p class="animate-pulse">"Loading…"</p> } }

// app/error.rs
pub fn error(err: PageError) -> impl IntoView { view! { <h1>{err.status}</h1><p>{err.message}</p> } }

// app/not_found.rs
pub fn not_found() -> impl IntoView { view! { <h1>"Not found"</h1> } }
```

Layouts nest from the root down. When an async page has a `loading.rs` in
its folder (or a parent), the response is **streamed**
when the page takes longer than 100 ms. The document, the
layouts and the loading view are sent at once. The page content follows when
its data is ready and replaces the loading view in place. A page that fails after
streaming started shows `error.rs` too, but the status stays `200`. Without a
`loading.rs`, the server waits and sends the complete page.

## Islands and signals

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

Use islands from any page: `view! { <Counter initial=3 /> }`. Everything
else on the page stays static HTML. Island props must be `Serialize + Deserialize`.

## Server functions

```rust
// src/api.rs — shared by server and browser code
use chyabrung::prelude::*;

#[server]
pub async fn add_todo(title: String) -> Result<Todo, ServerFnError> {
    let db: chyabrung::db::Db = chyabrung::ui::server_fn::state()?;   // server-only paths go inside the body
    let id = db.table("todos").insert_get_id(&json!({ "title": title })).await?;
    Ok(db.table("todos").find(id).await?)
}
```

On the server, `#[server]` keeps the function and exposes it at
`POST /_chy/fn/add_todo`. In the browser build, the body becomes a `fetch`
call to that endpoint, including the CSRF header. Call it from an island:

```rust
let add = move |_| leptos::task::spawn_local(async move {
    match add_todo(title.get()).await {
        Ok(todo) => set_status.set(format!("Added #{}", todo.id)),
        Err(e) => set_status.set(e.message),
    }
});
```

Inside server functions: `server_fn::state::<T>()`, `server_fn::extract::<Auth>().await`
and `server_fn::context()`. Return `ServerFnError::with_status(422, "...")`
for user-facing errors. `#[server(name = "custom")]` sets the endpoint name.

**Shared types**: put request/response structs (like `Todo`) in modules
compiled for both targets. They're plain `Serialize + Deserialize` Rust types.

## Hydration build

`chy new my-app --template fullstack` creates an app with all of this set up.
To add islands to an existing app, set up the browser bundle. In `Cargo.toml`:

```toml
[lib]
crate-type = ["cdylib", "rlib"]

[features]
hydrate = ["chyabrung/hydrate"]

[target.'cfg(not(target_arch = "wasm32"))'.dependencies]
chyabrung = { version = "0.2", features = ["sqlite", "auth", "ui"] }

[target.'cfg(target_arch = "wasm32")'.dependencies]
wasm-bindgen = "0.2"
```

In `src/lib.rs`:

```rust
#[cfg(all(feature = "hydrate", target_arch = "wasm32"))]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn hydrate() { chyabrung::ui::hydrate_islands(); }
```

`chy dev` rebuilds the bundle on every change. `chy build` compiles it for
production with `--target wasm32-unknown-unknown --features hydrate`,
runs `wasm-bindgen` into `dist/pkg/` and optimizes with `wasm-opt` if
installed. Pages automatically load `/pkg/app.js` when `dist/pkg/app.js` exists.
Without the bundle, pages still render fully on the server; islands just
aren't interactive.

## Static site generation

`chy build --static` runs your binary with `--export dist/site` and copies
`public/` and `dist/pkg/`. Support it in `main`:

```rust
if let Some(dir) = chyabrung::ui::ssg::export_requested() {
    let svc = app.into_service()?;
    chyabrung::ui::ssg::export(&svc, &routes::pages().static_paths(), &dir).await?;
    return Ok(());
}
```

`static_paths()` lists every static route plus the dynamic ones declared
with `static_params()`. Output: `/` → `index.html`, `/blog/a` → `blog/a/index.html`.

## Tailwind CSS

`style/app.css`:

```css
@import "tailwindcss";
@source "../app";
@source "../src";
```

`chy dev` runs Tailwind in watch mode and `chy build` produces minified
`public/app.css`. It uses the standalone CLI from `PATH` or `./bin/tailwindcss`,
falling back to `npx @tailwindcss/cli`. The document links `/assets/app.css`
automatically when `public/app.css` exists. Serve it with `.static_files("/assets", "public")`.

## Hot reload

`chy dev` sets `CHY_LIVE_RELOAD`. The document then includes a tiny script
that reloads the browser after each successful rebuild.
