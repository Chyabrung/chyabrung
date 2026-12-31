# Messages over Redis

The easiest choice when you already use Redis for the [cache](cache.md) or
[jobs](jobs.md). It needs Redis 6.2 or newer, or Valkey.

```sh
chy add services redis
```

```ini
MESSAGES_URL=redis://127.0.0.1:6379
```

With a password: `redis://:secret@127.0.0.1:6379`. With `/2` at the end, messages use
database 2.

Then [ask and emit](services.md) as usual.

## What you can rely on

- **Events are kept.** They wait in Redis while a service is down, from the first
  time that service ran. Each event name keeps its last 100,000 events.
- **An event is handled at least once.** If a copy crashes while handling one, another
  copy takes it over after two minutes. So an event can arrive twice: make its
  handler [safe to repeat](services-errors.md#the-same-event-twice).
- **Questions are not kept.** Nobody waits for a late answer.
- `*` in names does not work. Add one `messages.on` for each event.

Events are lost if Redis itself restarts without saving. Turn on `appendonly yes` in
its settings to keep them.

## Other languages

An event is an entry of the stream `chy:event:<name>` with the fields `data` (JSON) and
`headers` (a JSON object of texts):

```sh
redis-cli XADD chy:event:orders.paid '*' data '{"order":7}' headers '{}'
```

A question is JSON pushed to the list `chy:ask:<name>`. The answer is published to the
channel in `answer_to`, with the same `id`:

```json
{ "id": "1", "answer_to": "my-answers", "headers": {}, "data": { "order": 7 } }
```

```json
{ "id": "1", "status": 200, "data": 12 }
```
