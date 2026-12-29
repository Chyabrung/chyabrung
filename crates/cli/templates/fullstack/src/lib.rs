use chyabrung::prelude::*;

pub mod routes;

#[model]
pub struct Todo {
    pub id: i64,
    pub title: String,
    pub done: bool,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

pub fn migrator() -> Result<Migrator> {
    Ok(chyabrung::db::migrations!())
}

pub fn app(db: Db, key: Key) -> App {
    App::new()
        .state(db)
        .middleware(request_id())
        .middleware(logger())
        .middleware(compression())
        .middleware(secure_headers())
        .middleware(sessions(key))
        .middleware(csrf())
        .static_files("/assets", "public")
        .routes(routes::routes)
}

pub fn static_paths() -> Vec<String> {
    routes::static_paths()
}
