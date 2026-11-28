//! # Web routes: pages people open in a browser
//!
//! The landing page. Put marketing pages, a pricing page or a dashboard
//! here. JSON endpoints belong in `api.rs`.

use chyabrung::prelude::*;
use chyabrung::tenancy::Tenant;

/// The browser routes.
pub fn routes(route: &mut Route) {
    // On the main domain: the product. On a workspace subdomain: its name.
    route.get("/", |t: Option<Tenant>| async move {
        match t {
            Some(t) => Json(json!({ "workspace": t.name })),
            None => Json(json!({ "product": "Chyabrung SaaS", "signup": "POST /api/signup" })),
        }
    });
}
