# {{app_name}}

<img src="public/favicon.svg" alt="" width="20"> An app built with [Chyabrung](https://github.com/Chyabrung/chyabrung).

It uses PostgreSQL. Set `DB_USERNAME` and `DB_PASSWORD` in `.env`; the database
itself is created on the first start.

```sh
chy dev      # http://127.0.0.1:2007, rebuilds on save, reloads the browser
chy test
```

## Where things go

```
{{app_name}}/
├── views/                   ★ the pages, in HTML
│   ├── layouts/app.chy.rs       the page frame around every page
│   ├── components/ui.chy.rs     buttons, forms, dialogs, tables: yours to change
│   └── errors/                  404.chy.rs and error.chy.rs, shown when something fails
├── src/
│   ├── main.rs              starts the app (rarely edited)
│   ├── lib.rs               the app setup
│   ├── models/user.rs       the users of your app
│   └── routes/
│       ├── web.rs               ★ the URLs of the pages and what they do
│       └── api.rs               the JSON API, under /api
├── migrations/              Rust files that create and change tables; `users` and `sessions` are there
├── style/app.css            Tailwind source, built to public/app.css
├── public/                  static files, served at /assets/...
├── tests/                   automated tests
├── .env                     secrets and local settings (not in git)
└── chyabrung.toml           app settings: name, host, port
```

The first page is the welcome page. To show your own, run `chy make:view home` and
change its line in `src/routes/web.rs` to `route.view("/", "home").name("home");`.

## Add to it

```sh
chy make:auth                                               # an API to register and log in
chy make:view about                                         # a page
chy make:resource Post --fields "title,body:text"           # a table with a JSON API
chy db:migrate                                              # create the new tables
chy add mail storage                                        # more framework features
```

Every visitor can use a new route. To ask for a login first, add
`.middleware(require_auth())` to it.

Changes sent to `/api` need a CSRF token, which your pages send by themselves. Other
clients, such as a mobile app, log in with a Bearer token:
[Authentication](https://chyabrung.com/docs/auth/).
