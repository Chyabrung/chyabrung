# {{app_name}}

A blog built with [Chyabrung](https://github.com/Chyabrung/chyabrung) 🥁: server-rendered
pages from `app/`, SQL migrations, CSRF-protected forms and Tailwind CSS.

```sh
chy migrate && chy db:seed
chy dev                 # http://127.0.0.1:2007, rebuilds on save, reloads the browser
cargo test
chy build --static      # pre-render pages to dist/site
```

- Pages: `app/page.rs` (`/`), `app/posts/[slug]/page.rs`, `app/posts/new/page.rs`, `app/about/page.rs`
- Routes: `src/routes/web.rs` (the `app/` pages and the post form) and `src/routes/api.rs` (`GET /api/posts`, `GET /api/posts/{slug}`)
- Styles: `style/app.css` → `public/app.css` (put the Tailwind standalone CLI in `./bin/tailwindcss`)
