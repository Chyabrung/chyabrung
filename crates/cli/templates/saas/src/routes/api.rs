//! # API routes: the JSON API
//!
//! `POST /signup` works on the main domain. Everything else runs on a
//! workspace subdomain (`acme.example.test`) or with an `X-Tenant: acme`
//! header, and only sees that workspace's data. Browser pages belong in `web.rs`.

use crate::{create_project, current_member, delete_project, invite, list_projects, login, logout, me, members, signup, tenant_guard};
use chyabrung::prelude::*;

/// Add the API routes to the app.
pub fn register(app: App, db: Db) -> App {
    app.post("/signup", signup).group("/", |r| {
        r.middleware(tenant_guard) // sessions must belong to this workspace
            .middleware(current_member(db)) // reload the member's role on every request
            .post("/login", login)
            .post("/logout", logout)
            .group("/", |r| {
                r.middleware(require_auth())
                    .get("/me", me)
                    .get("/projects", list_projects)
                    .post("/projects", create_project)
                    .delete("/projects/:id", delete_project)
                    .post("/members", invite)
                    .group("/members", |r| r.middleware(require_role("owner")).get("/", members))
            })
    })
}
