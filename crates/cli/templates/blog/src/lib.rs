use chyabrung::prelude::*;

pub mod routes;

#[model]
pub struct Post {
    pub id: i64,
    pub slug: String,
    pub title: String,
    pub body: String,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

pub fn slugify(title: &str) -> String {
    let s: String = title.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-")
}

pub fn migrator() -> Result<Migrator> {
    Ok(chyabrung::db::migrations!())
}

pub fn app(db: Db, key: Key) -> App {
    App::new()
        .state(db)
        .middleware(logger())
        .middleware(compression())
        .middleware(secure_headers())
        .middleware(timeout(std::time::Duration::from_secs(30)))
        .middleware(sessions(key))
        .middleware(csrf())
        .static_files("/assets", "public")
        .routes(routes::routes)
}

pub fn static_paths() -> Vec<String> {
    routes::static_paths()
}
