use crate::models::Status;
use chyabrung::prelude::*;

#[derive(Debug, Deserialize, Validate)]
pub struct TicketRequest {
    #[validate(required, max = 255)]
    pub subject: String,
    #[validate(required, max = 10000)]
    pub body: String,
    #[validate(one_of("low", "normal", "high"))]
    pub priority: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
pub struct CommentRequest {
    #[validate(required, max = 10000)]
    pub body: String,
}

#[derive(Debug, Deserialize, Validate)]
pub struct TicketQuery {
    pub q: Option<String>,
    pub status: Option<Status>,
    #[validate(min = 1)]
    pub page: Option<u64>,
}
