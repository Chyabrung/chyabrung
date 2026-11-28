use chyabrung::prelude::*;

#[model]
pub struct Comment {
    pub id: i64,
}

#[model]
pub struct Post {
    pub id: i64,
    #[morph_many]
    pub comments: Vec<Comment>,
}

fn main() {}
