# MQTT client

In an app, [`mqtt::publish` and `mqtt.on`](mqtt.md) are usually enough. Use a client of your own in
a program without an app, such as the one on a device, or for a second broker.

```rust
use chyabrung::mqtt::Client;

let client = Client::connect("mqtt://127.0.0.1:1883").await?;
client.publish("home/lamp", "on").await?;

let mut messages = client.subscribe("home/+/temperature").await?;
while let Some(message) = messages.next().await {
    println!("{}: {}", message.topic, message.text()?);
}
```

It speaks MQTT 5. For an old server: `Client::options(url).version_3().connect().await?`.

## Send

```rust
client.publish("home/lamp", "on")
    .qos(2)
    .retain()
    .expires(1.hours())
    .property("sent-by", "app")
    .await?;
```

| Option | Does |
|---|---|
| `.qos(0)` | sent once, perhaps lost |
| `.qos(1)` | confirmed, perhaps twice. The default |
| `.qos(2)` | exactly once |
| `.retain()` | the broker keeps it: whoever subscribes later gets it at once. Send `""` to remove it |
| `.expires(time)` | thrown away when it could not be delivered in time |
| `.property(name, value)` | an extra value |
| `.later()?` | instead of `.await?`: put it in the buffer and go on |

`.await?` waits until the broker has the message.

## Receive

| Option | Does |
|---|---|
| `.qos(2)` | the highest QoS you want |
| `.group("workers")` | each message goes to one client of the group |
| `.no_local()` | not the messages you sent yourself |
| `.retained(RetainHandling::Never)` | not the latest message when you subscribe |

Dropping `messages` unsubscribes. To get a message again after a crash, confirm it when your work
is done:

```rust
while let Some((message, receipt)) = messages.next_with_receipt().await {
    save(&message).await?;
    drop(receipt); // now the broker may forget it
}
```

## Ask and answer

```rust
let answer = client.ask("lamps/kitchen/status", "").timeout(3.seconds()).await?;
```

On the other side:

```rust
client.answer(&question, data! { on: true }).await?;
```

## When the connection is lost

The client connects again by itself: after half a second, then after longer and longer waits up to
30 seconds. It subscribes again, and sends what waited. Up to 1000 messages wait in the meantime.

```rust
let client = Client::options("mqtt://one.example.com,two.example.com")
    .backoff(1.seconds(), 1.minutes())
    .offline_buffer(5000)
    .connect()
    .await?;
```

With several hosts, the next one is tried. `.start()?` instead of `.connect().await?` does not wait
for the first connection.

## Stay known to the broker

With a session, the broker keeps your messages while you are away:

```rust
let options = Client::options("mqtt://127.0.0.1:1883")
    .client_id("kitchen-display")
    .keep_session(1.days());
```

The name must be the same after each start, and no other program may use it. For an app, give these
options to `Mqtt::new(topics).options(options)`. After a start, subscribe within 30 seconds.

## Say that a device is gone

A last will is sent by the broker when the connection breaks without a goodbye:

```rust
let client = Client::options(url)
    .last_will(LastWill::new("devices/lamp/online", false).retain().delay(10.seconds()))
    .connect()
    .await?;
```

## Logins and encryption

```rust
Client::options("mqtts://broker.example.com").login("ann", "secret");

// A server with a certificate of your own authority, and one for this client.
Client::options("mqtts://broker.local")
    .tls(Tls::new().trust("ca.pem").certificate("lamp.pem", "lamp.key"));

// A token from an OAuth 2.0 server, renewed when it expires.
let token = ClientCredentials::new("https://login.example.com/token", "my-app", "secret");
Client::options("mqtts://broker.example.com").login_with(move || token.login());

// SCRAM-SHA-256: the password is never sent.
Client::options("mqtts://broker.example.com").method(Scram::login("ann", "secret"));
```

Passwords in `mqtt://` addresses travel without encryption. Outside your own computer, use
`mqtts://` or `wss://`.
