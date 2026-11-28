use chyabrung::prelude::*;

#[model]
pub struct Comment {
    pub id: i64,
    #[morph_to]
    pub commentable: String,
}

fn main() {}
