# {{app_name}}

A fullstack app built with [Chyabrung](https://github.com/Chyabrung/chyabrung) 🥁: HTML
pages from the server, with Rust scripts that run in the browser.

```sh
rustup target add wasm32-unknown-unknown   # once, for the Rust scripts
chy dev                                    # http://127.0.0.1:2007
cargo test
```

## Where things go

```
{{app_name}}/
├── views/                ★ the pages, in HTML
│   ├── layouts/app.chy.rs    the page frame around every page
│   ├── todos/index.chy.rs    the list, with a Rust script for search and checkboxes
│   ├── todos/show.chy.rs     one todo
│   ├── about.chy.rs          a counter in Rust
│   └── errors/               shown when something fails
├── src/
│   ├── main.rs           starts the app (rarely edited)
│   ├── lib.rs            the Todo model and the app setup
│   └── routes/
│       ├── web.rs            ★ the URLs of the pages and what they do
│       └── api.rs            the JSON API the scripts call
├── migrations/           Rust files that create and change tables
├── style/app.css         Tailwind source, built to public/app.css
├── public/               static files, served at /assets/...
└── tests/                automated tests
```

Rust that runs in the browser goes into the page:

```html
<button id="hello">Hello</button>

<script lang="rust">
    find("#hello").on_click(|| log("Hello from Rust"));
</script>
```

Links and forms change the page without a full reload. Add `data-reload` to
a link or form to turn that off for it.
