# Your own MQTT broker

The broker passes messages on between devices and apps. You can install one, such as Mosquitto, or
let your app be one:

```rust
// src/main.rs
use chyabrung::mqtt::{Account, Broker};

let broker = Broker::new()
    .listen("0.0.0.0:1883")
    .account(Account::new("sensors").password(sensor_password).publish("home/#"))
    .account(Account::new("display").password(display_password).subscribe("home/#"))
    .store("storage/mqtt")
    .start()
    .await?;

App::new()
    .mqtt(Mqtt::new(topics::topics).broker(&broker))
    .serve()
    .await;
```

Every MQTT 3.1.1 or 5 client can connect. Your own handlers reach the broker directly, without a
network.

To try it out, `Broker::new().listen("127.0.0.1:1883")` is enough. A broker without logins only
listens on your own computer.

`.store(folder)` keeps sessions, waiting messages and retained messages on the disk. Without it, they
are gone after a restart.

## Who may do what

An account may do nothing until you allow it:

```rust
Account::new("ann")
    .password("secret")
    .publish("home/{client}/#")   // send; `{client}` is the client's own name
    .subscribe("home/#")          // receive
    .topics("users/{user}/#")     // both; `{user}` is the account's name
    .deny("home/safe/#");         // never, whatever the lines above say
```

Look users up in your database instead:

```rust
Broker::new().login(|visitor: Visitor| async move {
    let device = find_device(visitor.token()?).await?;
    Ok(Account::new(device.name).topics("devices/{user}/#"))
});
```

Other ways to log in:

| | |
|---|---|
| Tokens from your app | `.login(JwtLogin::new(Jwt::from_env()?, \|who\| Account::new(who.id).topics("users/{user}/#")))` |
| Tokens of an OAuth 2.0 server | `.login(OAuthLogin::new(url, id, secret, \|token\| Ok(Account::new(token["sub"].as_str().unwrap_or_default()).topics("users/{user}/#"))))` |
| SCRAM-SHA-256 | `.method(Scram::users([("ann", "secret")]), \|user, _\| Ok(Account::new(user).topics("home/#")))` |
| A certificate | `visitor.certificate` in your own login |

A client is disconnected when its token expires.

## Encryption

```rust
Broker::new()
    .listen_tls("0.0.0.0:8883", Tls::new().certificate("broker.pem", "broker.key"));
```

TLS 1.2 and 1.3 are used. Renewed certificate files are read within an hour, without a restart. To
let in only devices with a certificate of your authority:

```rust
Tls::new()
    .certificate("broker.pem", "broker.key")
    .client_ca("devices-ca.pem")
    .revoked("revoked.pem")
```

## Browsers

Web pages speak MQTT over WebSockets. The easiest way is a route of your app, on the same port and
with the same certificate:

```rust
route.get("/mqtt", mqtt::websocket);
```

JavaScript then connects to `wss://your-app.com/mqtt`. Everything you put into the page can be read
by the visitor, so give each visitor a token instead of a shared password. Behind a proxy, set
[`TRUST_PROXY`](configuration.md), or all visitors count as one.

`.listen_web("0.0.0.0:8083")` and `.listen_web_tls(..)` open a port of their own.
`.allow_origin("https://other.example.com")` lets pages of another site use it.

## Limits

These protect the broker without any work from you:

| | Default | Change it |
|---|---|---|
| Clients | 10,000 | `.max_clients(50_000)` |
| Clients of an account | no limit | `.max_clients_per_account(5)` |
| Size of a message | 1 MB | `.max_packet_size(bytes)` |
| Messages a client sends in a second | no limit | `.messages_per_second(100)` |
| Wrong logins of an address | 10, then 15 minutes of waiting | `.lock_out(5, 1.hours())` |
| New connections of an address in a minute | no limit | `.connections_per_minute(60)` |
| Time a session is kept | 7 days | `.max_session(1.days())` |

More are in the [reference of `Broker`](https://docs.rs/chyabrung-mqtt). Addresses:

```rust
Broker::new()
    .allow_ips(["10.0.0.0/8", "192.168.1.7"])
    .block_ips(["10.6.6.6"])
    .behind_proxy(["10.0.0.1"]);   // a load balancer that sends the PROXY protocol
```

## Look at it, and step in

```rust
broker.clients();                       // who is connected
broker.stats();                         // numbers for a dashboard
broker.retained("home/lamp");           // the latest message of a topic
broker.publish("home/lamp", "on", false)?;
broker.disconnect("lamp-7");
```

```rust
Broker::new()
    .on_event(|event| tracing::info!("{event:?}"))           // logins, refusals, subscriptions
    .rule(|client, _action, topic| !topic.starts_with("private/") || client.user == "admin")
    .filter(|_client, message| (message.data.len() < 1000).then_some(message));
```

Need more than one broker? See [Several brokers](mqtt-cluster.md).
