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
