# Several MQTT brokers

One broker serves thousands of clients. Use several when one of them may fail, or when a building
needs its own.

## A cluster

The brokers of a cluster work as one. A message sent to one of them reaches the clients of all:

```rust
let cluster = Cluster::new("mqtt-1", "10.0.0.1:7883", secret)
    .peer("10.0.0.2:7883")
    .peer("10.0.0.3:7883");

let broker = Broker::new()
    .listen("0.0.0.0:1883")
    .store("storage/mqtt")
    .cluster(cluster)
    .start()
    .await?;
```

- Each broker needs a name of its own, and names all the others.
- All use the same secret, of 32 characters or more. Put it in `.env`.
- Keep the port between them (`7883`) closed for others, and add `.tls(..)` when the network between
  them is not yours.
- Their clocks must agree.

Retained messages are on every broker. Groups (`$share/..`) work over all of them. A client with a
session may come back to another broker, and its session moves there.

### Spread the clients

Give clients all addresses, and they use the next one when a broker is gone:

```rust
Client::options("mqtt://10.0.0.1,10.0.0.2,10.0.0.3")
```

Or put a load balancer in front. `.balance("mqtt-1.example.com:1883")` on each cluster sends new
clients to the broker with the fewest. Clients with MQTT 5 follow; older ones stay where they are.

### What a cluster does not do

- Messages that wait for a client that is away are on one broker only. If that broker fails, they
  come back when it starts again with its `.store(..)`.
- Messages for a broker that can't be reached at that moment are not kept for it.
- When a broker crashes, the last wills of its clients are not sent.

## A bridge

A bridge connects two brokers that stay separate, such as one in a house and one in the cloud:

```rust
let cloud = Client::options("mqtts://house-7:secret@mqtt.example.com")
    .client_id("house-7")
    .keep_session(1.days());

Broker::new()
    .listen("0.0.0.0:1883")
    .account(devices)
    .bridge(Bridge::new(cloud).send("home/#").receive("commands/#").prefix("houses/7/"));
```

`home/lamp` in the house is `houses/7/home/lamp` in the cloud. Messages wait while there is no
connection.
