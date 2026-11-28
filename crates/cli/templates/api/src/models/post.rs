use chyabrung::prelude::*;

/// A row of the `posts` table (created by `migrations/..._create_posts_table.rs`).
#[derive(Debug, Clone, Serialize, Deserialize, Model)]
#[model(timestamps)]
pub struct Post {
    pub id: i64,
    pub user_id: i64,
    pub title: String,
    pub body: String,
    pub published: bool,
    /// The user who wrote it, filled by `Post::query().with(&["author"])`.
    #[model(belongs_to(foreign_key = "user_id"))]
    #[serde(default)]
    pub author: Option<super::User>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

impl Post {
    /// Whether `user` may change this post: its author, or anyone with `permission`.
    pub fn can_be_changed_by(&self, user: &Identity, permission: &str) -> bool {
        user.id == self.user_id.to_string() || user.can(permission)
    }
}
