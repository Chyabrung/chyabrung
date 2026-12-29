use crate::{slugify, Post};
use chyabrung::prelude::*;

pub fn routes(route: &mut Route) {
    route.get("/", home).name("home");
    route.view("/about", "about").name("about");
    route.view("/posts/new", "posts.new").name("posts.new");
    route.post("/posts", store).name("posts.store");
    route.get("/posts/{slug}", show).name("posts.show");
}

async fn home() -> Result<View> {
    let posts = Post::query().order_by_desc("id").get().await?;
    Ok(view("home", data! { posts }))
}

async fn show(Path(slug): Path<String>) -> Result<View> {
    let post: Post = Post::query().where_("slug", slug).first_or_fail().await?;
    Ok(view("posts.show", data! { post }))
}

#[derive(Deserialize, Validate)]
struct NewPost {
    #[validate(required, max = 200)]
    title: String,
    #[validate(required)]
    body: String,
}

async fn store(input: NewPost) -> Result<Redirect> {
    let slug = slugify(&input.title);
    Post::create(&json!({ "slug": slug, "title": input.title, "body": input.body })).await?;
    Ok(Redirect::to(format!("/posts/{slug}")))
}

pub fn static_paths() -> Vec<String> {
    ["/", "/about"].map(String::from).to_vec()
}
