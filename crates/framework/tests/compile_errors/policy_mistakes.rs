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
    pub fn update(user: User, post: &Post) -> bool {
        user.id == post.id
    }
}

struct SelfPolicy;

#[policy]
impl SelfPolicy {
    pub fn update(&self, post: &Post) -> bool {
        post.id == 1
    }
}

struct MixedPolicy;

#[policy]
impl MixedPolicy {
    pub fn view(user: &User) -> bool {
        user.id == 1
    }
    pub fn update(post: &Post) -> bool {
        post.id == 1
    }
}

struct SilentPolicy;

#[policy]
impl SilentPolicy {
    pub fn view(user: &User) {
        let _ = user;
    }
}

#[derive(Deserialize, Validate)]
#[validate(authorize(PostPolicy::update, post))]
struct Input {
    title: String,
}

fn main() {}
