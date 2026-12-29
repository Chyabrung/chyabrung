use chyabrung::prelude::*;

mod api;
mod web;

pub use web::static_paths;

pub fn routes(route: &mut Route) {
    route.prefix("/api").group(api::routes);
    web::routes(route);
}
