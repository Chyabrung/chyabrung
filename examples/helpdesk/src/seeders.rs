use crate::models::{Ticket, User};
use chyabrung::prelude::*;

pub const DEMO_PASSWORD: &str = "helpdesk demo";

pub struct DemoSeeder;

#[async_trait]
impl Seeder for DemoSeeder {
    async fn run(&self, db: &Db) -> Result<()> {
        if User::on(db).exists().await? {
            return Ok(());
        }
        let hash = password::hash_async(DEMO_PASSWORD.into()).await?;
        for (name, email, role) in [("Asha", "agent@example.com", "agent"), ("Bibek", "customer@example.com", "customer")] {
            let hash = hash.clone();
            let person = User::factory().state(move |user| {
                user.name = name.into();
                user.email = email.into();
                user.role = role.into();
                user.password_hash = hash.clone();
            });
            let id = person.create(db).await?.remove(0).id;
            if role == "customer" {
                Ticket::factory().count(5).state(move |ticket| ticket.user_id = id).create(db).await?;
            }
        }
        Ok(())
    }
}

pub async fn run(db: &Db) -> Result<()> {
    chyabrung::db::run_seeders(db, &[&DemoSeeder]).await
}
