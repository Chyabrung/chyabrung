//! Messages that stay inside the app, when no `MESSAGES_URL` is set.

use crate::inbox::Inbox;
use crate::message::{matches, Message, Reply};
use crate::transport::{lock, Transport};
use chyabrung_core::{Error, Result};
use std::sync::{Arc, Mutex};

/// Messages between the services of one app, without a message server.
#[derive(Clone, Default, Debug)]
pub struct Memory {
    inboxes: Arc<Mutex<Vec<(uuid::Uuid, Inbox)>>>,
}

fn covers(names: &[String], name: &str) -> bool {
    names.iter().any(|n| matches(n, name))
}

#[async_trait::async_trait]
impl Transport for Memory {
    async fn emit(&self, message: Message) -> Result<()> {
        for (_, inbox) in lock(&self.inboxes).iter().filter(|(_, i)| covers(i.events(), &message.name)) {
            let (to, message) = (inbox.clone(), message.clone());
            inbox.spawn(async move {
                to.event(message).await;
            });
        }
        Ok(())
    }

    async fn ask(&self, message: Message) -> Result<Reply> {
        let found = lock(&self.inboxes).iter().find(|(_, i)| covers(i.questions(), &message.name)).map(|(_, i)| i.clone());
        match found {
            Some(inbox) => Ok(inbox.answer(message).await),
            None => Err(Error::unavailable(format!(
                "nobody in this app answers `{}`, and MESSAGES_URL is not set, so no other service can be reached",
                message.name
            ))),
        }
    }

    async fn listen(&self, inbox: Inbox) -> Result<()> {
        if chyabrung_core::config::is_production() {
            tracing::warn!(service = inbox.service(), "MESSAGES_URL is not set, so messages stay inside this app");
        }
        let id = uuid::Uuid::new_v4();
        lock(&self.inboxes).push((id, inbox.clone()));
        inbox.stopped().await;
        lock(&self.inboxes).retain(|(i, _)| *i != id);
        inbox.finish().await;
        Ok(())
    }
}
