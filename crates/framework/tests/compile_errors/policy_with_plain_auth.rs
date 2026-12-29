use chyabrung::prelude::*;

#[model]
struct User {
    id: i64,
}

#[model]
struct Post {
    id: i64,
}

struct PostPolicy;

#[policy]
impl PostPolicy {
    pub fn update(user: &User, post: &Post) -> bool {
        user.id == post.id
    }
}

async fn identity(user: Auth, post: Post) -> Result<()> {
    user.authorize(PostPolicy::update, &post).await
}

fn main() {}
