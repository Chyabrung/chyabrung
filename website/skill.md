---
name: chyabrung
description: Build and change web apps with Chyabrung, the fullstack web framework for Rust. Use it when a project has `chyabrung` in its Cargo.toml, or when the user wants a new website, web app or API in Rust with Chyabrung.
---

# Building with Chyabrung

Chyabrung is a fullstack web framework for Rust: routes, HTML views, models,
login, jobs and deployment in one crate. Use what it has before adding another
crate or a JavaScript framework.

**Look it up.** Chyabrung is new, so do not guess names or arguments. The list of
all pages is https://chyabrung.com/llms.txt, and every page is Markdown at
`https://chyabrung.com/docs/<page>.md`. Read the page of a feature before using it.

## A new app

```sh
cargo install chyabrung-cli
chy new my-app
cd my-app
```

Set `DB_USERNAME` and `DB_PASSWORD` in `.env` (PostgreSQL), or ask the user to. Then:

```sh
chy db:migrate    # creates the database and its tables
chy dev           # http://127.0.0.1:2007, rebuilds on save
```

## Where things go

| | |
|---|---|
| `src/lib.rs` | the `App`: middleware, state, routes |
| `src/routes/web.rs`, `src/routes/api.rs` | URLs of pages, and of the JSON API under `/api` |
| `src/models/`, `src/controllers/`, `src/live/`, `src/jobs/` | made by the generators below |
| `views/**/*.chy.rs` | pages in HTML; despite the ending they hold HTML, not Rust |
| `views/layouts/app.chy.rs` | the frame around every page |
| `migrations/` | tables, in Rust |
| `public/` | files served at `/assets/...` |
| `style/app.css` | Tailwind source |
| `tests/` | tests |

## Generate, then edit

Generators register modules and routes, so run them instead of writing files by hand:

```sh
chy make:resource Post --fields "title,body:text"   # model, migration, controller, routes, test
chy make:model Tag --fields "name" -m               # model and migration
chy make:view posts.index                           # views/posts/index.chy.rs
chy make:live TodoList                              # a page whose buttons call Rust
chy make:react Chart                                # a React component, after `chy add react`
chy make:job SendInvoice
chy make:schedule
chy add mail storage                                # turn on more features
```

`chy --help` lists the rest.

## How code looks

Every file starts with `use chyabrung::prelude::*;`.

```rust
pub fn routes(route: &mut Route) {
    route.get("/", home).name("home");
    route.get("/posts/{id}", show).name("posts.show");
    route.get("/admin", admin).middleware(require_auth());
}

async fn home() -> Result<View> {
    let posts = Post::query().latest().limit(10).get().await?;
    Ok(view("home", data! { posts }))
}

async fn show(post: Post) -> View {
    view("posts.show", data! { post })
}
```

A model as an argument is loaded from the URL, or the visitor gets a 404. A type
with `#[derive(Deserialize, Validate)]` as an argument is validated first. Return
`Result` and use `?`; errors become the right page or JSON.

```html
{% extends "layouts.app" %}

{% block title %}Posts{% endblock %}

{% block content %}
    {% for post in posts %}
        <a href="/posts/{{ post.id }}">{{ post.title }}</a>
    {% else %}
        <p>No posts yet.</p>
    {% endfor %}
{% endblock %}
```

## Which page for what

| Need | Read |
|---|---|
| Routes, parameters, controllers | https://chyabrung.com/docs/routing.md |
| Forms and rules | https://chyabrung.com/docs/validation.md |
| Returning errors, error pages | https://chyabrung.com/docs/error-handling.md |
| Layouts, components, forms in HTML | https://chyabrung.com/docs/views.md |
| Buttons and inputs that call Rust without JavaScript | https://chyabrung.com/docs/live.md |
| Charts, editors, npm packages in React | https://chyabrung.com/docs/react.md |
| Vue, a mobile app or a separate frontend | https://chyabrung.com/docs/frontend.md |
| Models, saving | https://chyabrung.com/docs/models.md |
| Relationships | https://chyabrung.com/docs/relationships.md |
| Enums and JSON columns, changing values before saving | https://chyabrung.com/docs/casts.md |
| Connections, transactions, raw SQL, search | https://chyabrung.com/docs/database.md |
| Every query method | https://chyabrung.com/docs/query-builder.md |
| Lists in pages | https://chyabrung.com/docs/pagination.md |
| Tables | https://chyabrung.com/docs/migrations.md |
| Rows to start with, fake data | https://chyabrung.com/docs/seeding.md, https://chyabrung.com/docs/factories.md |
| Login and roles | https://chyabrung.com/docs/auth.md |
| Work in the background, regular tasks | https://chyabrung.com/docs/jobs.md, https://chyabrung.com/docs/scheduling.md |
| Several things at once, locks | https://chyabrung.com/docs/concurrency.md |
| Limits on requests | https://chyabrung.com/docs/rate-limiting.md |
| Tests | https://chyabrung.com/docs/testing.md |
| Going live | https://chyabrung.com/docs/deployment.md |
| Moving an app to a newer version | https://chyabrung.com/docs/upgrading.md |

## Rules

- Prefer views and live pages. Write JavaScript only when the user asks for it.
- `{{ value }}` is escaped. Use `|safe` only for HTML you made yourself.
- New routes are open to everyone. Add `.middleware(require_auth())` or a policy
  where a login is needed, and check in every action who may do it.
- Keep passwords and keys in `.env`. Never print them or commit them.
- Change tables with a new migration, never by editing one that has run.
- Do not deploy, or drop tables with `chy db:fresh`, unless the user asks.

## Before you say it is done

```sh
chy check    # mistakes in views, with file and line
chy test
```

Fix what they report, then open the page in `chy dev` and look at it.
