# Messages over RabbitMQ

A message server for work that must not get lost.

```sh
chy add rabbitmq
```

```ini
MESSAGES_URL=amqp://guest:guest@127.0.0.1:5672
```

Encrypted: `amqps://...`. With a virtual host: `amqp://guest:guest@127.0.0.1:5672/shop`.

Then [ask and emit](services.md) as usual. Queues are created for you.

## What you can rely on

- **Events are kept on disk.** They wait while a service is down, from the first time
  that service ran.
- **An event is handled at least once.** If a copy crashes while handling one,
  RabbitMQ gives it to another. So an event can arrive twice: make its handler
  [safe to repeat](services-errors.md#the-same-event-twice).
- `*` and `**` work in names. `**` is what RabbitMQ calls `#`.

> When a service no longer listens to an event, delete its binding in RabbitMQ. Until
> then the event still arrives, and is thrown away.

## Other languages

| What | Where |
|---|---|
| events | the topic exchange `chy.events`; the name is the routing key |
| events of a service | the queue `<service>:events` |
| questions | the queue with the name of the question; answer to `reply_to` with the same `correlation_id` |

The data is JSON. An answer with a header `status` of `400` or more is an
[error](services-errors.md).
