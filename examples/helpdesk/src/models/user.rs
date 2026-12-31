use chyabrung::prelude::*;

#[model(guarded = ["role"])]
pub struct User {
    pub id: i64,
    pub name: String,
    pub email: String,
    #[serde(skip_serializing, default)]
    pub password_hash: String,
    pub role: String,
    pub email_verified_at: Option<Timestamp>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl User {
    pub fn identity(&self) -> Identity {
        Identity::new(self.id.to_string()).with_name(&self.name).with_role(&self.role)
    }

    pub fn is_agent(&self) -> bool {
        self.role == "agent"
    }
}

impl Factory for User {
    fn definition(fake: &mut Faker) -> Self {
        User {
            id: 0,
            name: fake.name(),
            email: fake.email(),
            password_hash: "no password yet".into(),
            role: "customer".into(),
            email_verified_at: Some(now().into()),
            created_at: None,
            updated_at: None,
        }
    }
}
