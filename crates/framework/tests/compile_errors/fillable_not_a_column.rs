use chyabrung::prelude::*;

#[model(fillable = ["title", "body"])]
pub struct Post {
    pub id: i64,
    pub title: String,
}

fn main() {}
