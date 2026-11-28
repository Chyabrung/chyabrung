use crate::Post;
use chyabrung::prelude::*;

pub fn routes(route: &mut Route) {
    route.get("/posts", posts);
    route.get("/posts/{slug}", post);
}

async fn posts() -> Result<Json<Vec<Post>>> {
    Ok(Json(Post::query().order_by_desc("id").get().await?))
}

async fn post(Path(slug): Path<String>) -> Result<Json<Post>> {
    let post: Option<Post> = Post::query().where_("slug", slug).first().await?;
    post.map(Json).ok_or_else(|| Error::not_found("Post not found"))
}
