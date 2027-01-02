//! Notifications sent by a worker.

use crate::channel::{Delivery, Tools};
use chyabrung_core::Result;
use chyabrung_jobs::{Job, JobContext};
use serde::{Deserialize, Serialize};

/// The job of `notify_later`, for every kind of notification:
///
/// ```ignore
/// Worker::new(queue).register::<SendNotification>().state(channels)
/// ```
///
/// It sends email with the `Mailer` of the worker, or else the one from `.env`.
#[derive(Debug, Serialize, Deserialize)]
pub struct SendNotification {
    pub(crate) delivery: Delivery,
}

#[async_trait::async_trait]
impl Job for SendNotification {
    const NAME: &'static str = "chy.notification";

    async fn handle(&self, ctx: &JobContext) -> Result<()> {
        let tools = Tools {
            channels: ctx.state().ok(),
            #[cfg(feature = "mail")]
            mailer: ctx.state().ok(),
        };
        self.delivery.send(&tools).await
    }
}
