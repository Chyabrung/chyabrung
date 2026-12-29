# {{app_name}}

A fullstack app built with [Chyabrung](https://github.com/Chyabrung/chyabrung) 🥁: pages
rendered on the server, and islands that run in the browser.

```sh
rustup target add wasm32-unknown-unknown   # once
cargo install wasm-bindgen-cli             # once
chy dev                                    # http://127.0.0.1:2007
cargo test
```

## Where things go

```
{{app_name}}/
├── app/                 the pages: each folder is a URL (server only)
├── src/
│   ├── lib.rs           types used by both the server and the browser
│   ├── components.rs    islands: components that run in the browser
│   ├── api.rs           server functions: called from islands, run on the server
│   ├── server.rs        routes, form handlers and middleware (server only)
│   └── main.rs          starts the app
├── migrations/          Rust files that create and change tables
├── style/app.css        Tailwind source, built to public/app.css
└── tests/               automated tests
```

Links and forms change the page without a full reload. Add `data-reload` to
a link or form to turn that off for it.
