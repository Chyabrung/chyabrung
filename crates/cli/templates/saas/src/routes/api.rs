//! # API routes: the JSON API
//!
//! Every URL here starts with `/api` (see `mod.rs`). `POST /api/signup`
//! works on the main domain. Everything else runs on a workspace subdomain
//! (`acme.example.test`) or with an `X-Tenant: acme` header, and only sees
//! that workspace's data. Browser pages belong in `web.rs`.

use crate::{create_project, current_member, delete_project, invite, list_projects, login, logout, me, members, signup, tenant_guard};
use chyabrung::prelude::*;

/// The API routes, all under `/api`.
pub fn routes(route: &mut Route) {
    route.post("/signup", signup);

    // Sessions must belong to this workspace, and the member is reloaded
    // on every request so role changes apply at once.
    route.middleware(tenant_guard).middleware(current_member).group(|route| {
        route.post("/login", login);
        route.post("/logout", logout);

        route.middleware(require_auth()).group(|route| {
            route.get("/me", me);
            route.get("/projects", list_projects);
            route.post("/projects", create_project);
            route.delete("/projects/{id}", delete_project);
            route.post("/members", invite);
            route.get("/members", members).middleware(require_role("owner"));
        });
    });
}
