# Your own transport

Messages can travel through anything that carries data: another message server, a queue of
your cloud, a table in the database. Write how, and the rest stays the same: handlers,
validation, middleware, retries and tests.

```rust
use chyabrung::prelude::*;
use chyabrung::service::{Inbox, Message, Reply, Transport};

pub struct Board {
    api: BoardApi,
}

#[async_trait]
impl Transport for Board {
    async fn emit(&self, message: Message) -> Result<()> {
        self.api.pin(&message.name, message.headers, message.data).await
    }

    async fn ask(&self, message: Message) -> Result<Reply> {
        Err(Error::unavailable(format!("the board can't answer `{}`", message.name)))
    }

    async fn listen(&self, inbox: Inbox) -> Result<()> {
        while !inbox.is_stopped() {
            inbox.ready_for_events().await;
            for note in self.api.read(inbox.service(), inbox.events()).await? {
                let (to, api) = (inbox.clone(), self.api.clone());
                inbox.spawn(async move {
                    let mut message = Message::received(note.name, note.data);
                    message.headers = note.headers;
                    if to.event(message).await {
                        api.done(note.id).await;
                    }
                });
            }
        }
        Ok(())
    }
}
```

```rust
App::new().service(Service::new("orders", messages::messages).transport(Board::new()))
```

`BoardApi` stands for the library of your server.

## Sending

- `emit` returns when the message is safely handed over.
- `ask` returns the answer as a `Reply`: `Reply::ok(json)`, or `Reply::error(&error)`. You
  need no timeout: the framework stops waiting for you.
- Carry the `headers` along. They hold the id of the message and what the sender added.

## Listening

`listen` runs until the app stops, and gives messages to the `Inbox`:

| Method | What it does |
|---|---|
| `service()` | the name of the service. Copies with the same name share the work |
| `questions()`, `events()` | the names to listen to. Events may contain `*` and `**` |
| `answer(message).await` | runs the handler of a question and gives the `Reply` to send back |
| `event(message).await` | runs the handlers of an event, with retries. `false` means the app stopped before it was done: deliver it again later |
| `spawn(future)` | handles a message in the background. The app waits for it when it stops |
| `ready_for_questions()`, `ready_for_events()` | waits until there is room for one more |
| `stopped().await`, `is_stopped()` | the app is stopping: take no more messages |

When the connection is lost, return an error. It is logged, and `listen` is called again
after a short wait.

## Names you can't use

If your server can't do `*`, say so when the app starts:

```rust
fn check(&self, inbox: &Inbox) -> Result<()> {
    match inbox.events().iter().find(|name| name.contains('*')) {
        Some(name) => Err(Error::internal(format!("the board has no `*`: {name}"))),
        None => Ok(()),
    }
}
```
