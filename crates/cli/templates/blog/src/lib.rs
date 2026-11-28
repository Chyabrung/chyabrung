//! {{app_name}} — a blog built with Chyabrung.

use chyabrung::prelude::*;
use std::collections::HashMap;

pub mod routes;

/// A blog post.
#[derive(Debug, Clone, Serialize, Deserialize, Model)]
pub struct Post {
    pub id: i64,
    pub slug: String,
    pub title: String,
    pub body: String,
    pub created_at: Option<String>,
}

/// Turn a title into a URL slug.
pub fn slugify(title: &str) -> String {
    let s: String = title.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-")
}

#[derive(Deserialize, Validate)]
struct NewPost {
    #[validate(required, max = 200)]
    title: String,
    #[validate(required)]
    body: String,
}

async fn create_post(session: Session, Form(form): Form<HashMap<String, String>>) -> Result<Redirect> {
    let input = NewPost {
        title: form.get("title").cloned().unwrap_or_default(),
        body: form.get("body").cloned().unwrap_or_default(),
    };
    if let Err(e) = input.validate() {
        session.flash("error", &e.to_string())?;
        return Ok(Redirect::to("/posts/new"));
    }
    let slug = slugify(&input.title);
    Post::create(&json!({ "slug": slug, "title": input.title, "body": input.body, "created_at": chyabrung::db::model::now() }))
        .await?;
    Ok(Redirect::to(format!("/posts/{slug}")))
}

/// Migrations from `migrations/`.
pub fn migrator() -> Result<Migrator> {
    Ok(chyabrung::db::migrations!())
}

/// Build the app.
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
        // Every URL: `src/routes/web.rs` (pages) and `src/routes/api.rs` (JSON API).
        .routes(routes::routes)
        // The `app/` pages last, so their "not found" page answers every other URL.
        .pages(routes::pages())
}

/// Paths to pre-render with `chy build --static`.
pub fn static_paths() -> Vec<String> {
    routes::static_paths()
}
