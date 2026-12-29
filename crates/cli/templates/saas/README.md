# {{app_name}}

A multi-tenant SaaS backend built with [Chyabrung](https://github.com/Chyabrung/chyabrung) 🥁:
subdomain tenancy, session login, roles & permissions, tenant-scoped data,
queued welcome emails (database queue) and a scheduler.

```sh
chy dev
curl -X POST http://127.0.0.1:2007/api/signup -H 'content-type: application/json'   -d '{"workspace":"acme","company":"Acme","name":"Ann","email":"ann@acme.test","password":"password123"}'
curl -c jar -X POST http://acme.localhost:2007/api/login -H 'content-type: application/json'   -d '{"email":"ann@acme.test","password":"password123"}'
curl -b jar http://acme.localhost:2007/api/projects
```

Set `BASE_DOMAIN` in `src/lib.rs` to your production domain and point a
wildcard DNS record (`*.example.com`) at your server.

## Where things go

```
{{app_name}}/
├── src/
│   ├── main.rs              starts the web server, the job worker and the scheduler
│   ├── lib.rs               ★ the app: signup, login, members, projects,
│   │                        roles and permissions, the welcome-email job
│   └── routes/
│       ├── web.rs               pages for browsers (/)
│       └── api.rs               the JSON API (/api/...)
├── templates/mail/          email designs: layout.html and welcome_mail.html
├── migrations/              Rust files that create the tenants, users and projects tables
├── tests/                   automated tests
├── .env                     secrets and local settings (not in git)
└── chyabrung.toml           app settings: name, port, database, deploy
```

How a request finds its tenant: `acme.example.com` → the `acme` row of
`tenants` → `Tenant` in handlers. `TenantDb` queries only that tenant's
rows, so one tenant never sees another's data. Roles map to permissions in
`permissions_for` in `src/lib.rs`, and handlers check them with
`user.require_permission("projects.create")`.

