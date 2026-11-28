use chyabrung::prelude::*;
use chyabrung::tenancy::Tenant;

pub fn routes(route: &mut Route) {
    route.get("/", |t: Option<Tenant>| async move {
        match t {
            Some(t) => Json(json!({ "workspace": t.name })),
            None => Json(json!({ "product": "Chyabrung SaaS", "signup": "POST /api/signup" })),
        }
    });
}
