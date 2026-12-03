use crate::models::{Post, User};
use chyabrung::prelude::*;

pub struct StatsController;

#[controller]
impl StatsController {
    async fn index() -> Result<Json<serde_json::Value>> {
        let stats = Cache::remember("stats", 1.minutes(), || async {
            Ok(json!({ "users": User::query().count().await?, "posts": Post::query().count().await? }))
        })
        .await?;
        Ok(Json(stats))
    }
}
