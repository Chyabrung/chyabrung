use chyabrung::prelude::*;

pub mod routes;
pub mod seeders;
pub mod models;
pub mod requests;
pub mod responses;
pub mod controllers;
pub mod policies;
pub mod mail;
pub mod middleware;

pub fn migrator() -> Result<Migrator> {
    Ok(chyabrung::db::migrations!())
}

pub fn app(db: Db, key: Key) -> App {
    App::new()
        .state(db)
        .middleware(request_id())
        .middleware(logger())
        .middleware(secure_headers())
        .middleware(timeout(std::time::Duration::from_secs(30)))
        .state(key.clone())
        .middleware(database_sessions(key))
        .middleware(csrf())
        .static_files("/assets", "public")
        .openapi(OpenApi::new("helpdesk", env!("CARGO_PKG_VERSION")))
        .routes(routes::routes)
}

pub fn static_paths() -> Vec<String> {
    routes::static_paths()
}
