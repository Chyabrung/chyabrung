use crate::models::{Ticket, User};
use chyabrung::prelude::*;

pub struct TicketPolicy;

#[policy]
impl TicketPolicy {
    pub fn view(user: &User, ticket: &Ticket) -> Access {
        if user.is_agent() || user.id == ticket.user_id {
            Access::allow()
        } else {
            Access::deny_as_not_found()
        }
    }

    pub fn assign(user: &User, _ticket: &Ticket) -> Access {
        if user.is_agent() {
            Access::allow()
        } else {
            Access::deny("Only support agents take tickets.")
        }
    }
}
