# Messages over NATS

A small, very fast message server.

```sh
chy add nats
```

```ini
MESSAGES_URL=nats://127.0.0.1:4222
```

With a login: `nats://ann:secret@127.0.0.1:4222`. Encrypted: `tls://nats.example.com:4222`.
Several servers: `nats://one:4222,nats://two:4222`.

Then [ask and emit](services.md) as usual.

## What you can rely on

- **Events are not kept.** A service that is down misses them, and an event is lost
  when the copy that handles it crashes. For orders and payments, take
  [RabbitMQ](services-rabbitmq.md) or [Redis](services-redis.md).
- **A question nobody answers fails at once** with a `503`, without waiting.
- `*` and `**` work in names. `**` is what NATS calls `>`.

## Other languages

Names are subjects, the data is JSON, and questions are normal NATS requests:

```sh
nats request orders.total '{"order":7}'
nats publish orders.paid '{"order":7}'
```

If an answer has a header `status` of `400` or more, it is an [error](services-errors.md).
