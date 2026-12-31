# Messages over MQTT

The language of devices: sensors, lamps, meters. Your app can listen to them, and
services can use it to talk to each other.

```sh
chy add mqtt
```

```ini
MESSAGES_URL=mqtt://127.0.0.1:1883
```

With a login: `mqtt://ann:secret@127.0.0.1:1883`. Encrypted: `mqtts://...`.

The server must know **MQTT 5** with shared subscriptions, as Mosquitto, EMQX and
HiveMQ do.

## Listen to devices

A sensor sends `21.5` to the topic `home/kitchen/temperature`. MQTT puts a slash between
words, and you may write names that way too:

```rust
messages.on("home/*/temperature", measured);
```

```rust
use chyabrung::service::Message;

async fn measured(message: Message, Json(degrees): Json<f64>) {
    println!("{}: {degrees} °C", message.name);
}
```

`*` is what MQTT calls `+`, and `**` is what it calls `#`. `home.*.temperature` means the
same as `home/*/temperature`.

If a device sends text that is not JSON, take a `String` instead of `Json<T>`.

Tell a device something:

```rust
service::emit("home/kitchen/lamp", data! { on: true }).await?;
```

## What you can rely on

- **Events are not kept.** A service that is down misses them.
- `emit` waits until the server has the message.
- Devices may use MQTT 3.1.1. Only the server needs version 5.

## Other languages

Names are topics, and the data is JSON. A question carries a response topic and
correlation data; answer there with the same correlation data. If an answer has the user
property `status` of `400` or more, it is an [error](services-errors.md).
