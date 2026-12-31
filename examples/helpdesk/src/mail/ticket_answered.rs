use chyabrung::prelude::*;

#[derive(Serialize)]
pub struct TicketAnswered {
    pub name: String,
    pub agent: String,
    pub subject: String,
    pub answer: String,
    pub url: String,
}

impl Mailable for TicketAnswered {
    fn subject(&self) -> String {
        format!("Re: {}", self.subject)
    }
}
