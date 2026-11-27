//! Create, read, update and delete posts.

use crate::models::Post;
use crate::requests::{PageQuery, PostRequest};
use chyabrung::prelude::*;

/// `GET /api/posts?page=1&per_page=10`: published posts, newest first.
pub async fn index(State(db): State<Db>, Valid(Query(q)): Valid<Query<PageQuery>>) -> Result<Json<Page<Post>>> {
    let page = Post::query(&db)
        .where_("published", true)
        .latest()
        .paginate(q.page.unwrap_or(1), q.per_page.unwrap_or(10))
        .await?;
    Ok(Json(page))
}

/// `POST /api/posts` (logged in)
pub async fn store(
    Auth(user): Auth,
    State(db): State<Db>,
    State(cache): State<Cache>,
    Valid(Json(input)): Valid<Json<PostRequest>>,
) -> Result<(StatusCode, Json<Post>)> {
    let post = Post::create(
        &db,
        &json!({
            "user_id": user.id.parse::<i64>().unwrap_or_default(),
            "title": input.title,
            "body": input.body,
            "published": input.published,
        }),
    )
    .await?;
    cache.forget("stats").await?;
    Ok((StatusCode::CREATED, Json(post)))
}

/// `GET /api/posts/:id` (`404` if it does not exist)
pub async fn show(State(db): State<Db>, Path(id): Path<i64>) -> Result<Json<Post>> {
    Ok(Json(Post::find(&db, id).await?))
}

/// `PUT /api/posts/:id` (the author or an editor)
pub async fn update(
    Auth(user): Auth,
    State(db): State<Db>,
    Path(id): Path<i64>,
    Valid(Json(input)): Valid<Json<PostRequest>>,
) -> Result<Json<Post>> {
    let mut post = Post::find(&db, id).await?;
    if !post.can_be_changed_by(&user, "posts.update") {
        return Err(Error::forbidden("You can only change your own posts."));
    }
    post.title = input.title;
    post.body = input.body;
    post.published = input.published;
    post.save(&db).await?;
    Ok(Json(post.refresh(&db).await?))
}

/// `DELETE /api/posts/:id` (the author or an admin)
pub async fn destroy(
    Auth(user): Auth,
    State(db): State<Db>,
    State(cache): State<Cache>,
    Path(id): Path<i64>,
) -> Result<StatusCode> {
    let post = Post::find(&db, id).await?;
    if !post.can_be_changed_by(&user, "posts.delete") {
        return Err(Error::forbidden("You can only change your own posts."));
    }
    post.delete(&db).await?;
    cache.forget("stats").await?;
    Ok(StatusCode::NO_CONTENT)
}
