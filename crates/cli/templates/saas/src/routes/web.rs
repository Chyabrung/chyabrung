//! # Web routes: pages people open in a browser
//!
//! The landing page. Put marketing pages, a pricing page or a dashboard
//! here. JSON endpoints belong in `api.rs`.

use chyabrung::prelude::*;
use chyabrung::tenancy::Tenant;

/// Add the browser pages to the app.
pub fn register(app: App) -> App {
    // On the main domain: the product. On a workspace subdomain: its name.
    app.get("/", |t: Option<Tenant>| async move {
        match t {
            Some(t) => Json(json!({ "workspace": t.name })),
            None => Json(json!({ "product": "Chyabrung SaaS", "signup": "POST /signup" })),
        }
    })
}
