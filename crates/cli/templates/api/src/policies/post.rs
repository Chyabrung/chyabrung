use crate::models::Post;
use chyabrung::prelude::*;

pub struct PostPolicy;

#[policy]
impl PostPolicy {
    pub fn update(user: &Identity, post: &Post) -> Access {
        Self::owner_or(user, post, "posts.update")
    }

    pub fn delete(user: &Identity, post: &Post) -> Access {
        Self::owner_or(user, post, "posts.delete")
    }
}

impl PostPolicy {
    fn owner_or(user: &Identity, post: &Post, permission: &str) -> Access {
        if user.id == post.user_id.to_string() || user.has_permission(permission) {
            Access::allow()
        } else {
            Access::deny("You can only change your own posts.")
        }
    }
}
