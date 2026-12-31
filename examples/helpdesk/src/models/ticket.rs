use super::{Comment, User};
use chyabrung::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Open,
    Answered,
    Closed,
}

impl From<Status> for Value {
    fn from(status: Status) -> Self {
        Value::from_json(json!(status))
    }
}

#[model(searchable = ["subject", "body"])]
pub struct Ticket {
    pub id: i64,
    pub subject: String,
    pub body: String,
    pub priority: String,
    pub status: Status,
    pub user_id: i64,
    pub agent_id: Option<i64>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    #[belongs_to(foreign_key = "user_id")]
    pub customer: Option<User>,
    #[belongs_to]
    pub agent: Option<User>,
    #[has_many]
    pub comments: Vec<Comment>,
}

impl Factory for Ticket {
    fn definition(fake: &mut Faker) -> Self {
        Ticket {
            id: 0,
            subject: fake.sentence(5),
            body: fake.paragraph(2),
            priority: "normal".into(),
            status: Status::Open,
            user_id: 0,
            agent_id: None,
            created_at: None,
            updated_at: None,
            customer: None,
            agent: None,
            comments: vec![],
        }
    }
}
