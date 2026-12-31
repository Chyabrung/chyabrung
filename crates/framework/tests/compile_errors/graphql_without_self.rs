use chyabrung::prelude::*;

struct Query;

#[graphql::object]
impl Query {
    async fn mine(session: Session) -> Result<bool> {
        Ok(session.get::<bool>("a").is_some())
    }
}

fn main() {}
