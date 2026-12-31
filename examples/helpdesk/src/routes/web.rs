use chyabrung::prelude::*;

pub fn routes(route: &mut Route) {
    route.get("/", || async { Redirect::to("/docs") }).name("home");
}

pub fn static_paths() -> Vec<String> {
    vec![]
}
