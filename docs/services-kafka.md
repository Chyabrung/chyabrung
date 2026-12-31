# Messages over Kafka

For a large stream of events that many services read, each at its own pace. It needs
Kafka 3.9 or newer, or Redpanda, and Rust 1.95 to build.

```sh
chy add kafka
```

```ini
MESSAGES_URL=kafka://127.0.0.1:9092
```

| Address | What for |
|---|---|
| `kafka://one:9092,two:9092` | several servers |
| `kafka://ann:secret@host:9092` | a login |
| `kafka://ann:secret@host:9092?mechanism=scram-sha-512` | a login with SCRAM (`scram-sha-256` or `scram-sha-512`) |
| `kafka+ssl://...` | encrypted |

Then [ask and emit](services.md) as usual. Topics are created for you, with the
number of partitions that your server uses for new topics.

## Events in order

Events with the same key are handled one after another, in the order you sent them:

```rust
service::emit("orders.changed", &order).key(order.id.to_string()).await?;
```

Without a key, they spread over all partitions, and nothing is said about their order.
An event that [is tried again](services-errors.md#events-that-fail) holds up the ones
behind it in its partition.

At most as many copies of a service share the work as a topic has partitions.

## What you can rely on

- **Events are kept** as long as your server keeps them, usually 7 days. A service gets
  them from the first time it ran.
- **An event is handled at least once.** After a crash, the last ones can arrive again:
  make handlers [safe to repeat](services-errors.md#the-same-event-twice).
- `*` in names does not work. Add one `messages.on` for each event.
- **Questions work, but slowly.** Kafka is made for events. For many questions, take
  [NATS](services-nats.md) or [gRPC](services-grpc.md).

## Other languages

A name is a topic, a service is a consumer group, and the value is JSON. A question
carries the headers `question-id` and `answer-to`. Send the answer to that topic, with the
same `question-id` and a header `status`.
