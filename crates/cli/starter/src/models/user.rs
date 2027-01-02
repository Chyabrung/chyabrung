use chyabrung::prelude::*;

#[model(guarded = ["email_verified_at"])]
pub struct User {
    pub id: i64,
    pub name: String,
    pub email: String,
    #[serde(skip_serializing, default)]
    pub password_hash: String,
    pub email_verified_at: Option<Timestamp>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl User {
    pub fn identity(&self) -> Identity {
        Identity::new(self.id.to_string()).with_name(&self.name)
    }
}
