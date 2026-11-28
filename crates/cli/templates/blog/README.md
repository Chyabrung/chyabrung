# {{app_name}}

A blog built with [Chyabrung](https://github.com/Chyabrung/chyabrung) 🥁: server-rendered
pages from `app/`, SQL migrations, CSRF-protected forms and Tailwind CSS.

```sh
chy migrate && chy db:seed
chy dev                 # http://127.0.0.1:2007, rebuilds on save, reloads the browser
cargo test
chy build --static      # pre-render pages to dist/site
```

## Where things go

```
{{app_name}}/
├── app/                     ★ the pages: each folder is a URL
│   ├── layout.rs                the page frame around every page
│   ├── page.rs                  /            the list of posts
│   ├── about/page.rs            /about
│   ├── posts/[slug]/page.rs     /posts/{slug} one post
│   ├── posts/new/page.rs        /posts/new   the form for a new post
│   ├── error.rs                 the page shown when something fails
│   └── not_found.rs             the 404 page
├── src/
│   ├── main.rs              starts the app (rarely edited)
│   ├── lib.rs               the Post model, the post form handler and the app setup
│   └── routes/
│       ├── web.rs               the app/ pages and the form
│       └── api.rs               GET /api/posts, GET /api/posts/{slug}
├── migrations/              Rust files that create and change tables
├── database/seeds/          sample posts for development (chy db:seed)
├── style/app.css            Tailwind source, built to public/app.css
├── public/                  static files, served at /assets/...
├── tests/                   automated tests
├── .env                     secrets and local settings (not in git)
└── chyabrung.toml           app settings: name, port, database, deploy
```

A page is a function in `app/<path>/page.rs`. It can be `async` and load
data: `Post::query().latest().get().await?`. Put the Tailwind standalone CLI
in `./bin/tailwindcss` to build the styles.

The `Post` model in `src/lib.rs` is a struct with `#[model]` on top; its
`created_at` and `updated_at` are filled in for you.
