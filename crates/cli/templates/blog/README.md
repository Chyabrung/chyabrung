# {{app_name}}

A blog built with [Chyabrung](https://github.com/Chyabrung/chyabrung) 🥁: HTML pages
from `views/`, SQL migrations, CSRF-protected forms and Tailwind CSS.

```sh
chy migrate && chy db:seed
chy dev                 # http://127.0.0.1:2007, rebuilds on save, reloads the browser
cargo test
chy build --static      # pre-render pages to dist/site
```

## Where things go

```
{{app_name}}/
├── views/                   ★ the pages, in HTML
│   ├── layouts/app.chy.rs       the page frame around every page
│   ├── home.chy.rs              the list of posts
│   ├── about.chy.rs             the about page
│   ├── posts/show.chy.rs        one post
│   ├── posts/new.chy.rs         the form for a new post
│   └── errors/                  404.chy.rs and error.chy.rs, shown when something fails
├── src/
│   ├── main.rs              starts the app (rarely edited)
│   ├── lib.rs               the Post model and the app setup
│   └── routes/
│       ├── web.rs               ★ the URLs of the pages and what they do
│       └── api.rs               GET /api/posts, GET /api/posts/{slug}
├── migrations/              Rust files that create and change tables
├── database/seeds/          sample posts for development (chy db:seed)
├── style/app.css            Tailwind source, built to public/app.css
├── public/                  static files, served at /assets/...
├── tests/                   automated tests
├── .env                     secrets and local settings (not in git)
└── chyabrung.toml           app settings: name, port, database, deploy
```

A page has two parts: a function in `src/routes/web.rs` that loads the data, and
the HTML file in `views/` that shows it:

```rust
async fn home() -> Result<View> {
    let posts = Post::query().order_by_desc("id").get().await?;
    Ok(view("home", data! { posts }))
}
```

`chy make:view posts.edit` creates `views/posts/edit.chy.rs`. While `chy dev` runs,
a change to a view shows at once, without a rebuild. Put the Tailwind standalone
CLI in `./bin/tailwindcss` to build the styles.

The `Post` model in `src/lib.rs` is a struct with `#[model]` on top; its
`created_at` and `updated_at` are filled in for you.
