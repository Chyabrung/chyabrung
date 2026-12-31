use crate::models::{Comment, Ticket, User};
use chyabrung::prelude::*;

#[resource(User)]
pub struct PersonResource;

impl JsonResource for PersonResource {
    fn to_array(&self) -> JsonValue {
        json!({ "id": self.id, "name": self.name, "role": self.role })
    }
}

#[resource(Comment)]
pub struct CommentResource;

impl JsonResource for CommentResource {
    fn to_array(&self) -> JsonValue {
        json!({
            "id": self.id,
            "body": self.body,
            "author": PersonResource::when_loaded(&self.author),
            "created_at": self.created_at,
        })
    }
}

#[resource(Ticket)]
pub struct TicketResource;

impl JsonResource for TicketResource {
    fn to_array(&self) -> JsonValue {
        json!({
            "id": self.id,
            "subject": self.subject,
            "body": self.body,
            "priority": self.priority,
            "status": self.status,
            "customer": PersonResource::when_loaded(&self.customer),
            "agent": PersonResource::when_loaded(&self.agent),
            "comments": CommentResource::collection(self.comments.clone()),
            "created_at": self.created_at,
            "updated_at": self.updated_at,
        })
    }
}
