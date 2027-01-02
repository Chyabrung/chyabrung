# MQTT

The language of devices: sensors, lamps, meters, doors. A device sends a message to a
**topic**, such as `home/kitchen/temperature`, and a **broker** passes it on to everybody who
listens to that topic. Your app can listen, answer, and show it on a page at once.

```sh
chy add mqtt
```

## Listen to devices

Say which topics you want, and which function handles them:

```rust
// src/topics.rs
use chyabrung::prelude::*;

pub fn topics(mqtt: &mut Topics) {
    mqtt.on("home/{room}/temperature", measured);
}

async fn measured(Path(room): Path<String>, Json(degrees): Json<f64>) {
    println!("{room}: {degrees} °C");
}
```

```rust
// src/main.rs
App::new()
    .mqtt(Mqtt::new(topics::topics))
    .serve()
    .await;
```

```ini
# .env
MQTT_URL=mqtt://127.0.0.1:1883
```

That is all. Your app connects, subscribes, and connects again by itself when the connection is
lost.

| In a topic | Means |
|---|---|
| `{room}` | one part, given to your function by `Path` |
| `{rest...}` | everything that follows |
| `+`, `#` | the same, without a name |

A handler takes what handlers of routes take: `Json`, `State`, your database. Take a `String` when
a device sends plain text, and `mqtt::Message` for the topic, the QoS and the other values.

With a login, write `mqtt://ann:secret@host`. Encrypted connections begin with `mqtts://`, and
WebSockets with `ws://` or `wss://`.

No broker yet? [Your app can be one](mqtt-broker.md).

## Send a message

Anywhere in your app:

```rust
mqtt::publish("home/kitchen/lamp", "on").await?;
mqtt::publish("home/kitchen/lamp", data! { on: true, color: "red" }).await?;
```

Ask a device something, and wait for the answer. The device needs MQTT 5:

```rust
let answer = mqtt::ask("lamps/kitchen/status", "").await?;
println!("{}", answer.text()?);
```

More about sending is on the page [MQTT client](mqtt-client.md).

## Show it on a page

**Live pages.** When a message arrives, the part of the page with this name loads again:

```rust
mqtt.on("home/{room}/temperature", save_temperature);
mqtt.refresh("home/+/temperature", "temperatures");
```

The page listens to `temperatures` as described in [live updates](interactive.md). Many messages in
a short time become one visit, at most two in a second.

**Your own JavaScript.** Send the messages as server-sent events, or over a WebSocket:

```rust
async fn events() -> Result<Sse> {
    mqtt::sse("home/+/temperature").await
}

async fn socket(ws: WebSocketUpgrade) -> Result<Response> {
    mqtt::socket(ws, "home/+/temperature").await
}
```

Each message is `{ "topic": "home/kitchen/temperature", "data": 21.5 }`. Whoever may open the route
sees the messages, so put [your login](auth.md) in front.

## Send it on to another website

```rust
mqtt.forward("alarm/#", "https://example.com/hooks/alarm").header("authorization", "Bearer abc");
```

## Only some messages, or other data

```rust
mqtt.on("home/{room}/temperature", too_hot)
    .only(|message| message.json::<f64>().is_ok_and(|degrees| degrees > 30.0));

mqtt.on("old/{id}/status", status).map(|mut message| {
    message.data = message.data.to_ascii_lowercase().into();
    Some(message) // `None` leaves the message out
});
```

## When something goes wrong

- **Your function fails:** it is tried again, 3 times in all, with a longer wait each time. Data that
  can't be read (a `4xx` error) is not tried again. Change it with `.tries(5, 2.seconds())`.
- **Your app crashes:** a message with QoS 1 or 2 is confirmed when your function is done. For
  the broker to keep messages while your app is away, give it a [session](mqtt-client.md#stay-known-to-the-broker).
- **Too many messages:** 50 are handled at the same time, and the others wait at the broker.
  Change it with `.at_once(200)`.
- **Your app runs several times:** each copy gets every message. With `.group("workers")`, each
  message goes to one of them.

A message can arrive twice. Write handlers that may run twice for the same message.

```rust
mqtt.on("orders/{id}", print_label).qos(2).group("printers");
```

`MQTT_URL` and topics are for devices. For messages between your own apps, see
[services](services.md), which can travel over MQTT too.
