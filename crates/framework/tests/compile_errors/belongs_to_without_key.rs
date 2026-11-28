use chyabrung::prelude::*;

#[model]
pub struct User {
    pub id: i64,
}

#[model]
pub struct Post {
    pub id: i64,
    #[belongs_to]
    pub author: Option<User>,
}

fn main() {}
