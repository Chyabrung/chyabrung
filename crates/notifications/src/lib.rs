//! # chyabrung-notifications
//!
//! Tell a user something: by email, in a list on your site, or through a
//! channel of your own such as SMS.
//!
//! ```ignore
//! pub struct OrderShipped { pub order_id: i64 }
//!
//! impl Notification<User> for OrderShipped {
//!     fn via(&self, _user: &User) -> Vec<Channel> {
//!         vec![Channel::Database, Channel::Mail]
//!     }
//!     fn data(&self, _user: &User) -> JsonValue {
//!         json!({ "order_id": self.order_id })
//!     }
//!     fn mail(&self, user: &User) -> Result<MailMessage> {
//!         Ok(MailMessage::new("Your order is on its way").text(format!("Hi {}!", user.name)))
//!     }
//! }
//!
//! user.notify(OrderShipped { order_id: 7 }).await?;
//! user.notifications().unread().get().await?;
//! ```
//!
//! `chy make:notification OrderShipped` makes one, with the table.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod channel;
mod fake;
#[cfg(feature = "jobs")]
mod job;
mod stored;

pub use async_trait::async_trait;
pub use channel::{Channel, Channels, Message, NotificationChannel};
pub use fake::{fake, Fake, Sent};
#[cfg(feature = "jobs")]
pub use job::SendNotification;
pub use stored::{Notifications, StoredNotification};

use channel::Delivery;
use chyabrung_core::str::Str;
use chyabrung_core::{Error, Result};
use chyabrung_db::Model;
use std::future::Future;

/// Something to tell a user. `U` is who can get it, usually your `User`.
pub trait Notification<U: Notifiable>: Send + Sync + 'static {
    /// Where it goes: `vec![Channel::Database, Channel::Mail]`. Look at the
    /// user to respect what they chose.
    fn via(&self, user: &U) -> Vec<Channel>;

    /// What kind it is, stored with it. The name of the struct in snake_case:
    /// `OrderShipped` → `order_shipped`.
    fn kind(&self) -> String {
        let name = std::any::type_name::<Self>();
        let name = name.split('<').next().unwrap_or(name);
        name.rsplit("::").next().unwrap_or(name).snake()
    }

    /// What [`Channel::Database`] keeps, for the page that shows it.
    fn data(&self, user: &U) -> serde_json::Value {
        let _ = user;
        serde_json::Value::Null
    }

    /// The email of [`Channel::Mail`].
    #[cfg(feature = "mail")]
    fn mail(&self, user: &U) -> Result<chyabrung_mail::MailMessage> {
        let _ = user;
        Err(Error::internal(format!("The notification `{}` goes by email, but has no `fn mail`", self.kind())))
    }

    /// What one of your own channels gets. The same as [`data`](Self::data),
    /// unless you write something else.
    fn message(&self, user: &U, channel: &str) -> serde_json::Value {
        let _ = channel;
        self.data(user)
    }
}

/// Who can be notified: `impl Notifiable for User { ... }` on a `#[model]`.
pub trait Notifiable: Model {
    /// The address for [`Channel::Mail`].
    fn email(&self) -> Option<String> {
        None
    }

    /// The address for one of your own channels, such as a phone number for `"sms"`.
    fn address(&self, channel: &str) -> Option<String> {
        let _ = channel;
        None
    }

    /// Send a notification now, through each of its channels. When one fails,
    /// the others are still tried, and the first error is returned.
    fn notify<N: Notification<Self>>(&self, notification: N) -> impl Future<Output = Result<()>> + Send {
        async move {
            if fake::keep(self, &notification) {
                return Ok(());
            }
            let steps = Steps::of(self, &notification)?;
            let mut outcome = match steps.store {
                Some(row) => stored::insert(&row).await,
                None => Ok(()),
            };
            for delivery in steps.deliveries {
                if let Err(e) = delivery.send(&Default::default()).await {
                    tracing::error!(notification = %steps.kind, channel = delivery.channel(), "a notification was not sent: {}", e.message());
                    outcome = outcome.and(Err(e));
                }
            }
            outcome
        }
    }

    /// Send a notification in the background, with the app's `Queue`
    /// (`.state(queue)`). [`Channel::Database`] is written at once; every other
    /// channel is a job of its own, so trying one again does not repeat the others.
    ///
    /// The worker needs `.register::<SendNotification>()`.
    #[cfg(feature = "jobs")]
    fn notify_later<N: Notification<Self>>(&self, notification: N) -> impl Future<Output = Result<()>> + Send {
        async move {
            if fake::keep(self, &notification) {
                return Ok(());
            }
            let queue = chyabrung_core::extract::current_state::<chyabrung_jobs::Queue>()
                .ok_or_else(|| Error::internal("`notify_later` needs the queue: add `.state(queue)` to your app, or use `notify_on(&queue, ...)`"))?;
            self.notify_on(&queue, notification).await
        }
    }

    /// Like [`notify_later`](Self::notify_later), on this queue.
    #[cfg(feature = "jobs")]
    fn notify_on<N: Notification<Self>>(&self, queue: &chyabrung_jobs::Queue, notification: N) -> impl Future<Output = Result<()>> + Send {
        async move {
            if fake::keep(self, &notification) {
                return Ok(());
            }
            let steps = Steps::of(self, &notification)?;
            if let Some(row) = steps.store {
                stored::insert(&row).await?;
            }
            for delivery in steps.deliveries {
                queue.dispatch(SendNotification { delivery }).await?;
            }
            Ok(())
        }
    }

    /// The notifications kept for this user, newest first.
    fn notifications(&self) -> Notifications {
        Notifications::of(self)
    }

    /// The ones they have not read: `notifications().unread().get()`.
    fn unread_notifications(&self) -> impl Future<Output = Result<Vec<StoredNotification>>> + Send {
        let unread = self.notifications().unread();
        async move { unread.get().await }
    }
}

/// Everything to do for one notification. It is made before anything is sent,
/// so a mistake in one channel shows before another has gone out.
struct Steps {
    kind: String,
    store: Option<serde_json::Value>,
    deliveries: Vec<Delivery>,
}

impl Steps {
    fn of<U: Notifiable, N: Notification<U>>(user: &U, notification: &N) -> Result<Self> {
        let kind = notification.kind();
        let mut steps = Self { kind: kind.clone(), store: None, deliveries: Vec::new() };
        for channel in notification.via(user) {
            match channel {
                Channel::Database => steps.store = Some(stored::row(user, &kind, &notification.data(user))?),
                #[cfg(feature = "mail")]
                Channel::Mail => {
                    let to = user
                        .email()
                        .ok_or_else(|| Error::internal(format!("`{kind}` goes by email, but this user has no address: write `fn email` in `impl Notifiable`")))?;
                    steps.deliveries.push(Delivery::Mail { to, message: notification.mail(user)? });
                }
                #[cfg(not(feature = "mail"))]
                Channel::Mail => return Err(Error::internal("Notifications by email need the mail feature: run `chy add mail`")),
                Channel::Custom(name) => steps.deliveries.push(Delivery::Custom(Message {
                    channel: name.into(),
                    to: user.address(name),
                    user_id: user.primary_key_value().to_string(),
                    kind: kind.clone(),
                    data: notification.message(user, name),
                })),
            }
        }
        Ok(steps)
    }
}
