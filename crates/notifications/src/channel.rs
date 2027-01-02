//! Where notifications go.

use chyabrung_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

/// Where a notification goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Channel {
    /// The table `notifications`, for a list on your site.
    Database,
    /// An email.
    Mail,
    /// One of your own, by the name it has in [`Channels`]: `Channel::Custom("sms")`.
    Custom(&'static str),
}

/// What one of your own channels sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// The name of the channel.
    pub channel: String,
    /// The address from `Notifiable::address`, if there is one.
    pub to: Option<String>,
    /// The id of the user.
    pub user_id: String,
    /// The kind of notification, like `order_shipped`.
    pub kind: String,
    /// What `Notification::message` returned.
    pub data: serde_json::Value,
}

/// A channel of your own.
///
/// ```ignore
/// struct Sms;
///
/// #[async_trait]
/// impl NotificationChannel for Sms {
///     async fn send(&self, message: &Message) -> Result<()> {
///         let Some(phone) = &message.to else { return Ok(()) };
///         // call the SMS service
///         Ok(())
///     }
/// }
///
/// App::new().state(Channels::new().add("sms", Sms))
/// ```
#[async_trait::async_trait]
pub trait NotificationChannel: Send + Sync + 'static {
    /// Send one message. In the background, an error means: try again later.
    async fn send(&self, message: &Message) -> Result<()>;
}

/// Your own channels by name. Add it to the app, and to the worker if you
/// send in the background: `.state(channels)`.
#[derive(Clone, Default)]
pub struct Channels {
    all: HashMap<String, Arc<dyn NotificationChannel>>,
}

impl std::fmt::Debug for Channels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.all.keys()).finish()
    }
}

impl Channels {
    /// None yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a channel, for `Channel::Custom(name)`.
    pub fn add(mut self, name: impl Into<String>, channel: impl NotificationChannel) -> Self {
        self.all.insert(name.into(), Arc::new(channel));
        self
    }
}

/// What a worker has; in a request, the app's own are found without it.
#[derive(Default)]
pub(crate) struct Tools {
    pub(crate) channels: Option<Channels>,
    #[cfg(feature = "mail")]
    pub(crate) mailer: Option<chyabrung_mail::Mailer>,
}

/// One message on its way through one channel. It can wait in a queue.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Delivery {
    #[cfg(feature = "mail")]
    Mail { to: String, message: chyabrung_mail::MailMessage },
    Custom(Message),
}

impl Delivery {
    pub(crate) fn channel(&self) -> &str {
        match self {
            #[cfg(feature = "mail")]
            Self::Mail { .. } => "mail",
            Self::Custom(message) => &message.channel,
        }
    }

    pub(crate) async fn send(&self, tools: &Tools) -> Result<()> {
        match self {
            #[cfg(feature = "mail")]
            Self::Mail { to, message } => {
                let mailer = match &tools.mailer {
                    Some(mailer) => mailer.clone(),
                    None => chyabrung_mail::Mailer::current()?,
                };
                mailer.to(to).send(message.clone()).await
            }
            Self::Custom(message) => {
                let channels = tools.channels.clone().or_else(chyabrung_core::extract::current_state::<Channels>).unwrap_or_default();
                let name = &message.channel;
                let channel = channels.all.get(name).ok_or_else(|| {
                    Error::internal(format!("There is no notification channel `{name}`: add `.state(Channels::new().add(\"{name}\", ...))` to your app and your worker"))
                })?;
                channel.send(message).await
            }
        }
    }
}
