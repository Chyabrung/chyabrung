use chyabrung::prelude::*;

mod api;
mod web;

pub fn routes(route: &mut Route) {
    route.prefix("/api").group(api::routes);
    web::routes(route);
}
