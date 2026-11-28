use crate::models::User;
use chyabrung::prelude::*;

#[resource(User)]
pub struct UserResource;

impl JsonResource for UserResource {
    fn to_array(&self) -> JsonValue {
        json!({
            "id": self.id,
            "name": self.name,
            "email": self.email,
            "role": self.role,
            "joined_at": self.created_at,
        })
    }
}
