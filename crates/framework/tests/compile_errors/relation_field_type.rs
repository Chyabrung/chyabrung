use chyabrung::prelude::*;

#[model]
pub struct User {
    pub id: i64,
    #[has_many]
    pub posts: [i64; 2],
}

fn main() {}
