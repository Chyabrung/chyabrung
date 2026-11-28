use crate::models::Post;
use crate::requests::{PageQuery, PostRequest};
use crate::responses::PostResource;
use chyabrung::prelude::*;

pub struct PostController;

#[controller]
impl PostController {
    async fn index(input: PageQuery) -> Result<ResourceCollection<PostResource>> {
        let page = Post::query()
            .with(&["author"])
            .where_("published", true)
            .latest()
            .paginate(input.page.unwrap_or(1), input.per_page.unwrap_or(10))
            .await?;
        Ok(PostResource::collection(page))
    }

    async fn store(user: Auth, cache: Cache, input: PostRequest) -> Result<Resource<PostResource>> {
        let post = Post::create(&json!({
            "user_id": user.id.parse::<i64>().unwrap_or_default(),
            "title": input.title,
            "body": input.body,
            "published": input.published,
        }))
        .await?;
        cache.forget("stats").await?;
        Ok(PostResource::make(post).created())
    }

    async fn show(post: Post) -> Result<Resource<PostResource>> {
        let post = Post::query().with(&["author"]).where_("id", post.id).first_or_fail().await?;
        Ok(PostResource::make(post))
    }

    async fn update(user: Auth, mut post: Post, input: PostRequest) -> Result<Resource<PostResource>> {
        if !post.can_be_changed_by(&user, "posts.update") {
            return Err(Error::forbidden("You can only change your own posts."));
        }
        post.title = input.title;
        post.body = input.body;
        post.published = input.published;
        post.save().await?;
        Ok(PostResource::make(post.refresh().await?))
    }

    async fn destroy(user: Auth, cache: Cache, post: Post) -> Result<NoContent> {
        if !post.can_be_changed_by(&user, "posts.delete") {
            return Err(Error::forbidden("You can only change your own posts."));
        }
        post.delete().await?;
        cache.forget("stats").await?;
        Ok(NoContent)
    }
}
