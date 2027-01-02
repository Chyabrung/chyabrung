# Notifications

Tell a user something: by email, in a list behind the bell on your site, or through a
channel of your own such as SMS. You write it once and choose where it goes.

```rust
user.notify(OrderShipped { order_id: 7 }).await?;
```

To send an email to somebody who is not a user, use [Mail](mail.md).

## Make one

```sh
chy make:notification OrderShipped
chy db:migrate
```

The first time, this also turns on the features `notifications` and `mail`, makes the table
`notifications`, and adds `impl Notifiable` to your `User`. Then write what it says:

```rust
// src/notifications/order_shipped.rs
pub struct OrderShipped {
    pub order_id: i64,
}

impl Notification<User> for OrderShipped {
    fn via(&self, _user: &User) -> Vec<Channel> {
        vec![Channel::Database, Channel::Mail]
    }

    fn data(&self, _user: &User) -> JsonValue {
        json!({ "order_id": self.order_id })
    }

    fn mail(&self, user: &User) -> Result<MailMessage> {
        Ok(MailMessage::new("Your order is on its way").text(format!("Hi {}!", user.name)))
    }
}
```

| Write | For |
|---|---|
| `via` | where it goes. Look at `user` to respect what they chose |
| `data` | `Channel::Database`, and your own channels |
| `mail` | `Channel::Mail`. For a design from `templates/mail/`: `MailMessage::of(OrderShippedMail { .. })` |
| `message` | one of your own channels, when it needs something else than `data` |
| `kind` | another name than `order_shipped` |

`Notifiable` says where a user can be reached:

```rust
impl Notifiable for User {
    fn email(&self) -> Option<String> {
        Some(self.email.clone())
    }
}
```

## The list on your site

```rust
async fn index(user: Auth<User>) -> Result<Json<Page<StoredNotification>>> {     // chyabrung::db::Page
    Ok(Json(user.notifications().paginate(1, 20).await?))
}

async fn read(user: Auth<User>, Path(id): Path<i64>) -> Result<NoContent> {
    user.notifications().mark_read(id).await?;       // 404 when it is not theirs
    Ok(NoContent)
}
```

| `user.notifications()` | |
|---|---|
| `.get()` | the newest 50; `.take(10)` for another number |
| `.unread().get()` | only what they have not read |
| `.unread().count()` | the number on the bell |
| `.paginate(page, 20)` | one page |
| `.mark_read(id)`, `.mark_all_read()` | |
| `.delete(id)`, `.delete_all()` | `delete_all` also when you delete the account |

A `StoredNotification` has `id`, `kind`, `data`, `read_at` and `created_at`. It is in
`chyabrung::notification`.

## In the background

`notify` waits for the mail server. With a [queue](jobs.md), the visitor does not have to:

```rust
user.notify_later(OrderShipped { order_id: 7 }).await?;
```

This needs the feature `jobs` or `jobs-db`, the queue in your app (`.state(queue)`), and one line
in the worker, for all notifications together:

```rust
use chyabrung::notification::SendNotification;

Worker::new(queue).register::<SendNotification>().state(channels)
```

The list on your site is written at once. Each other channel is a job of its own: when the SMS
service is down, only the SMS is tried again, and the email is not sent twice. Outside a request,
use `user.notify_on(&queue, ...)`.

With `notify`, a channel that fails does not stop the others, and you get the first error.

## Your own channel

```rust
use chyabrung::notification::{async_trait, Channels, Message, NotificationChannel};

pub struct Sms;

#[async_trait]
impl NotificationChannel for Sms {
    async fn send(&self, message: &Message) -> Result<()> {
        let Some(phone) = &message.to else { return Ok(()) };      // this user has no phone
        // call the SMS service with `phone` and `message.data`
        Ok(())
    }
}

App::new().state(Channels::new().add("sms", Sms))
```

Send to it with `Channel::Custom("sms")`, and give the phone number in `impl Notifiable`:

```rust
fn address(&self, channel: &str) -> Option<String> {
    (channel == "sms").then(|| self.phone.clone())
}
```

## Testing

```rust
#[chyabrung::test]
async fn tells_the_buyer() {
    let sent = notification::fake();
    // ... ship the order
    sent.assert_sent_to(&ann, "order_shipped");
}
```

| Call | Checks |
|---|---|
| `assert_sent(kind)`, `assert_sent_to(&user, kind)` | it was sent |
| `assert_not_sent(kind)`, `assert_nothing_sent()` | it was not |
| `sent()` | everything, with its `channels` and `data` |

Nothing goes out while you keep `sent`.
