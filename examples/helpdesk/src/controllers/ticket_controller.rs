use crate::mail::TicketAnswered;
use crate::models::{Comment, Status, Ticket, User};
use crate::policies::TicketPolicy;
use crate::requests::{CommentRequest, TicketQuery, TicketRequest};
use crate::responses::TicketResource;
use chyabrung::prelude::*;

pub struct TicketController;

const DETAILS: &[&str] = &["customer", "agent", "comments.author"];

#[controller]
impl TicketController {
    async fn index(user: Auth<User>, Query(query): Query<TicketQuery>) -> Result<ResourceCollection<TicketResource>> {
        let mut tickets = Ticket::with(&["customer", "agent"]).latest();
        if !user.is_agent() {
            tickets = tickets.where_("user_id", user.id);
        }
        if let Some(status) = query.status {
            tickets = tickets.where_("status", status);
        }
        if let Some(words) = &query.q {
            tickets = tickets.search(words);
        }
        Ok(TicketResource::collection(tickets.paginate(query.page.unwrap_or(1), 20).await?))
    }

    async fn store(user: Auth<User>, input: TicketRequest) -> Result<Resource<TicketResource>> {
        let ticket = Ticket::create(&json!({
            "subject": input.subject,
            "body": input.body,
            "priority": input.priority.unwrap_or("normal".into()),
            "status": Status::Open,
            "user_id": user.id,
        }))
        .await?;
        Ok(details(ticket.id).await?.created())
    }

    async fn show(user: Auth<User>, ticket: Ticket) -> Result<Resource<TicketResource>> {
        user.authorize(TicketPolicy::view, &ticket).await?;
        details(ticket.id).await
    }

    async fn comment(user: Auth<User>, mut ticket: Ticket, input: CommentRequest) -> Result<Resource<TicketResource>> {
        user.authorize(TicketPolicy::view, &ticket).await?;
        let from_customer = user.id == ticket.user_id;
        Comment::create(&json!({ "ticket_id": ticket.id, "user_id": user.id, "body": input.body })).await?;

        ticket.status = if from_customer { Status::Open } else { Status::Answered };
        if !from_customer {
            ticket.agent_id = ticket.agent_id.or(Some(user.id));
        }
        ticket.save().await?;

        if !from_customer {
            let customer = User::find(ticket.user_id).await?;
            let url = absolute_url(&format!("/tickets/{}", ticket.id))?;
            Mail::to(&customer.email).send_later(TicketAnswered {
                name: customer.name,
                agent: user.name.clone(),
                subject: ticket.subject,
                answer: input.body,
                url,
            })?;
        }
        Ok(details(ticket.id).await?.created())
    }

    async fn assign(user: Auth<User>, mut ticket: Ticket) -> Result<Resource<TicketResource>> {
        user.authorize(TicketPolicy::assign, &ticket).await?;
        ticket.agent_id = Some(user.id);
        ticket.save().await?;
        details(ticket.id).await
    }

    async fn close(user: Auth<User>, mut ticket: Ticket) -> Result<Resource<TicketResource>> {
        user.authorize(TicketPolicy::view, &ticket).await?;
        ticket.status = Status::Closed;
        ticket.save().await?;
        details(ticket.id).await
    }

    async fn stats() -> Result<Json<JsonValue>> {
        let count = |status: Status| async move { Ticket::query().where_("status", status).count().await };
        Ok(Json(json!({
            "open": count(Status::Open).await?,
            "answered": count(Status::Answered).await?,
            "closed": count(Status::Closed).await?,
        })))
    }
}

async fn details(id: i64) -> Result<Resource<TicketResource>> {
    Ok(TicketResource::make(Ticket::with(DETAILS).find(id).await?))
}
