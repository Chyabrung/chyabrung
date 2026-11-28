use crate::{create_project, current_member, delete_project, invite, list_projects, login, logout, me, members, signup, tenant_guard};
use chyabrung::prelude::*;

pub fn routes(route: &mut Route) {
    route.post("/signup", signup);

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
