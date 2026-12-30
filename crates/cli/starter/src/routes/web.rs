use chyabrung::prelude::*;

pub fn routes(route: &mut Route) {
    route.get("/", welcome).name("home");
}

pub fn static_paths() -> Vec<String> {
    vec!["/".to_string()]
}
