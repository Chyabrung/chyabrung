//! # API routes: the JSON API
//!
//! For other apps and scripts that want the data, not the HTML pages.
//! Every URL here starts with `/api` (see `mod.rs`). Browser pages belong in `web.rs`.

use crate::Post;
use chyabrung::prelude::*;

/// The API routes, all under `/api`.
pub fn routes(route: &mut Route) {
    route.get("/posts", posts);
    route.get("/posts/{slug}", post);
}

/// `GET /api/posts`: every post, newest first.
async fn posts() -> Result<Json<Vec<Post>>> {
    Ok(Json(Post::query().order_by_desc("id").get().await?))
}

/// `GET /api/posts/{slug}`: one post (`404` if there is none).
async fn post(Path(slug): Path<String>) -> Result<Json<Post>> {
    let post: Option<Post> = Post::query().where_("slug", slug).first().await?;
    post.map(Json).ok_or_else(|| Error::not_found("Post not found"))
}
