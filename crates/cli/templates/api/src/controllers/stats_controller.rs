//! Site statistics, cached for a minute.

use crate::models::{Post, User};
use chyabrung::prelude::*;
use std::time::Duration;

/// `GET /api/stats`
pub async fn index(State(cache): State<Cache>) -> Result<Json<serde_json::Value>> {
    let stats = cache
        .remember("stats", Some(Duration::from_secs(60)), || async {
            Ok(json!({ "users": User::query().count().await?, "posts": Post::query().count().await? }))
        })
        .await?;
    Ok(Json(stats))
}
