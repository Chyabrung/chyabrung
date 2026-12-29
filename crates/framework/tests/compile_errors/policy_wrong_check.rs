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

async fn wrong_record(user: Auth<User>) -> Result<()> {
    user.authorize(PostPolicy::update, &*user).await
}

async fn wrong_name(user: Auth<User>, post: Post) -> Result<()> {
    user.authorize(PostPolicy::updte, &post).await
}

fn main() {}
