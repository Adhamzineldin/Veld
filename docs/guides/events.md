# Events

A service can publish events and subscribe to them. You declare the events and the channels in the contract, and Veld generates a typed publisher and a typed subscriber. The contract names no broker: a channel becomes a topic, and the code you write talks to a small `Transport` interface.

**What is built.** The language, `veld check`, `veld test`, `veld fmt`, `veld diff`, `veld export asyncapi` and the editor support know events. The three server generators, **Node, Java and Rust**, generate a typed publisher and subscriber with a memory transport that needs no broker, and, behind the option `messaging`, adapters for **Kafka** and **RabbitMQ**. Channels can carry `@retry`, `@deadLetter` and `@ordered`, a state change can send an event through an outbox (`emits`), and `veld test --live` runs event examples against a generated test handler.

**What has not happened.** The memory-transport part (sections 1 to 7, in Node) was run with the binary and with `tsc` when it was written. Everything else here, the Java and Rust servers, retries and the dead-letter copy, the inbox, the broker adapters and the outbox, has **not been run**: the tests are written and compile, and no broker was ever started for them. Read those sections as the design the generated code follows. The normative text is [`spec/events.md`](../../spec/events.md); the generated names per language are in [`spec/targets/typescript.md`](../../spec/targets/typescript.md) section 5f, [`spec/targets/java.md`](../../spec/targets/java.md) section 12 and [`spec/targets/rust.md`](../../spec/targets/rust.md) section 13.

## 1. Declare events, a channel and who uses it

```veld
/// Published when a booking is paid.
event BookingPaid {
  bookingId: uuid
  amount: decimal
  paidAt: datetime
  nights: int = 1

  rule positive: amount > 0
  rule shortStay: nights <= 30
    message "A stay is at most 30 nights"
}

/// Published when a booking is cancelled.
event BookingCancelled {
  bookingId: uuid
  note?: string
}

@topic("shop.bookings.v1")
channel BookingEvents {
  carries BookingPaid, BookingCancelled
  key bookingId
}

@auth(none)
service Bookings at "/bookings" {
  publishes BookingEvents
  get "/ping" ping() -> 204
}

/// A service without `at`: it has no endpoints, it only consumes.
service Notifications {
  subscribes BookingEvents as "notifications" {
    on BookingPaid      -> sendReceipt
    on BookingCancelled -> sendApology
  }
}
```

- An **`event`** is written like a model: fields, defaults, constraints and rules. It cannot be used as the type of a field or a parameter, and it has no `extends`.
- A **`channel`** says which events travel together. `key` names a field every carried event has; messages with the same key keep their order. `@topic` sets the topic name; without it the name comes from the package and the channel.
- **`publishes`** and **`subscribes`** go in a service. A subscription names a consumer group (`as "notifications"`) and one handler per event it wants. An event the channel carries and the subscription does not list is ignored.

## 2. Check it and test it without a broker

`veld check` reports the mistakes a broker would only show at run time: a key that one of the events lacks, two channels on one topic, a subscription to something that is not a channel, an event nobody carries.

An `example` states what an event reaches:

<!-- continues -->
```veld
example "a paid booking reaches the receipt handler" {
  given event BookingPaid { amount: 120.00 }
  expect Notifications.sendReceipt called
  expect Notifications.sendApology not called
}

example "an event that breaks a rule reaches nobody" {
  given event BookingPaid { amount: 0 }
  expect rejected
}
```

Fields you leave out are filled in, as in every example. `veld test` runs them:

```text
$ veld test
ok   a paid booking reaches the receipt handler
ok   an event that breaks a rule reaches nobody
✓ 2 passed
```

When an event is carried by more than one channel, say which one: `given event BookingPaid { … } on BookingEvents`.

## 3. Generate

With a Node server target, `veld generate` adds these files for a contract with events (a contract without events gets exactly the files it got before):

| File | What is in it |
|---|---|
| `events/bookings.ts` | the event types, each with its signature, schema and check function |
| `server/bookings-events.ts` | `createBookingsPublisher` |
| `server/notifications-events.ts` | `NotificationsEventHandlers` and `subscribeNotificationsEvents` |
| `runtime/events.ts` | the `Transport` interface, the memory transport, the envelope |

A service with events and no endpoints gets no HTTP handler. The event files are the same for every Node framework.

Java and Rust write the same pieces in their own idiom:

| | Node | Java | Rust |
|---|---|---|---|
| Publisher | `createBookingsPublisher(transport)` | `BookingsPublisher.create(transport)` | `create_bookings_publisher(transport, options)` |
| A published event | `publisher.bookingEvents.bookingPaid(event)` | `publisher.bookingEvents().bookingPaid(event)` | `publisher.booking_events().booking_paid(&event).await` |
| Handlers you write | `NotificationsEventHandlers` | `NotificationsEventHandlers` | `trait NotificationsEventHandlers` |
| Subscribe | `subscribeNotificationsEvents(transport, handlers, options)` | `NotificationsSubscriber.subscribe(transport, handlers)` | `subscribe_notifications_events(transport, handlers, options)` |
| Memory transport | `new veldEvents.MemoryTransport()` | `new MemoryTransport()` | `MemoryTransport::new()` |

The memory transport is for tests and for services that live in one process. The rest of this guide shows Node.

## 4. Publish and subscribe

```ts
import { createBookingsPublisher, subscribeNotificationsEvents, veldEvents } from './generated';

async function main(): Promise<void> {
  // One process, no broker: the memory transport delivers to every group that subscribed.
  const transport = new veldEvents.MemoryTransport();

  await subscribeNotificationsEvents(
    transport,
    {
      sendReceipt(event, meta) {
        console.log(`receipt for ${event.bookingId}: ${event.amount} (message ${meta.id})`);
      },
      sendApology(event) {
        console.log(`apology for ${event.bookingId}`);
      },
    },
    { onEventRejected: (e) => console.error(`rejected: ${e.reason}`) },
  );

  const publisher = createBookingsPublisher(transport);
  await publisher.bookingEvents.bookingPaid({
    bookingId: '0b5c9c3e-7a51-4c1f-9d7e-2f6a1f3b8c11',
    amount: '120.00',
    paidAt: '2026-06-10T12:00:00Z',
    nights: 2,
  });

  // A value that breaks a rule never leaves the publisher.
  try {
    await publisher.bookingEvents.bookingPaid({
      bookingId: '0b5c9c3e-7a51-4c1f-9d7e-2f6a1f3b8c11',
      amount: '0',
      paidAt: '2026-06-10T12:00:00Z',
      nights: 2,
    });
  } catch (err) {
    console.log(`not published: ${(err as Error).name}`);
  }

  await transport.idle();
}

void main();
```

```text
receipt for 0b5c9c3e-7a51-4c1f-9d7e-2f6a1f3b8c11: 120.00 (message 722c25ed-7389-40bc-9585-b2702edfae5f)
not published: ValidationError
```

- The publisher has one member per channel and one method per event. It applies defaults, validates the shape, checks the rules, and only then hands the bytes to the transport.
- The subscriber is one function per service. You implement the handler interface: one method per `on` line, with the typed event and the message's metadata (`id`, `source`, `type`, `subject`, `time`, `attempt`).
- **Delivery is at least once.** A handler that throws is called again with the same message, so a handler must be safe to run twice. The memory transport tries three times and then puts the message in a list a test can read (`transport.deadLetters()`).
- `transport.idle()` completes when everything published has been delivered, so a test never sleeps.

## 5. What a message looks like

The message is a [CloudEvents 1.0](https://cloudevents.io) envelope in JSON, written in one canonical form, so that every generator produces the same bytes for the same event:

```json
{
  "data": {
    "amount": "120.00",
    "bookingId": "5d2b3a0e-1c11-4a52-8d0f-0a4f1b7c9e21",
    "nights": 1,
    "paidAt": "2026-06-10T11:59:58Z"
  },
  "datacontenttype": "application/json",
  "id": "0b5c9c3e-6a57-4d0e-9a55-1f0f6c2f7a11",
  "source": "veld:bookings/Bookings",
  "specversion": "1.0",
  "subject": "5d2b3a0e-1c11-4a52-8d0f-0a4f1b7c9e21",
  "time": "2026-06-10T12:00:00Z",
  "type": "veld:bookings/BookingPaid@88c362a416ee3a4d",
  "veldrules": "0018ccc5f17d6c76"
}
```

`type` is the event's signature, `subject` is the key, and `veldrules` is a digest of the event's rules. A system that is not generated by Veld can read and write these messages: it is plain JSON with documented members.

## 6. What a consumer does with a message

In this order:

1. **Is it an envelope?** If not, the message is rejected as `malformed`.
2. **Is it an event this subscription handles?** If not, it is ignored. That is how a channel can gain an event without breaking the consumers that exist.
3. **Does the data have the right shape?** The consumer decodes with its own version of the event and ignores fields it does not know. A missing required field rejects the message as `shape`.
4. **Do the rules hold?** They are checked only when the publisher's rules digest equals the consumer's. When the two sides were generated from different versions of the rules, the consumer skips the check and tells you through `onContractMismatch`, instead of rejecting messages the publisher considered valid.
5. **The handler runs.**

A rejected message is **acknowledged**, so one bad message cannot block everything behind it, and it is reported to `onEventRejected` with the reason, the issues and the bytes. If you need to keep such messages, store them in that hook.

The hooks of a subscriber are `onEventRejected`, `onContractMismatch`, `onRuleViolation` and `onHandlerError`. A publisher takes `onRuleViolation`.

## 7. Rules on events

An event's rules are the invariants of [the rules guide](rules.md), with the same expressions. They run in the publisher, so a value that breaks one is never published, and in the consumer, when both sides have the same rules.

`@rollout(audit)` works on an event's rule too: the rule is evaluated on both sides and reported to `onRuleViolation`, and it never stops a publish or rejects a message. Use it to see what a new rule would reject before you enforce it.

## 8. Retry, dead letters and order

Three annotations on a channel say what happens to a message a consumer cannot handle. They sit before `channel`, once each:

```veld
event OrderPlaced {
  orderId: uuid
  quantity: int = 1

  rule atLeastOne: quantity >= 1
}

event OrderShipped {
  orderId: uuid
  carrier: string
}

/// Orders move through here.
@topic("shop.orders.v1")
@retry(max: 3, backoff: exponential)
@deadLetter
@ordered
channel OrderEvents {
  carries OrderPlaced, OrderShipped
  key orderId
}

@auth(none)
service Orders at "/orders" {
  publishes OrderEvents
  get "/ping" ping() -> 204
}

service Fulfilment {
  subscribes OrderEvents as "fulfilment" {
    on OrderPlaced  -> reserve
    on OrderShipped -> notifyCustomer
  }
}

example "a placed order is handled once even when it is delivered twice" {
  given event OrderPlaced { quantity: 2 }
  expect Fulfilment.reserve called once
}

example "an order that breaks its rule is rejected" {
  given event OrderPlaced { quantity: 0 }
  expect rejected
}
```

- **`@retry(max: n, backoff: fixed | exponential)`** bounds how often a consumer runs the handler again after it failed: `n + 1` runs in all. `max` is 0 to 100 and required; `backoff` is `exponential` unless you say `fixed`. The wait before the next run is 1 second (doubling up to 60 seconds for `exponential`); a consumer takes `retryDelayMs` and `retryMaxDelayMs` to change that, and a `sleep` function so a test does not wait. The retries are done by the **generated consumer**, not by the broker, so they behave the same on every transport. `meta.attempt` counts the runs.
- **`@deadLetter`** gives the channel a dead-letter topic, `<topic>.dlq` (`shop.orders.v1.dlq`). A message the consumer rejected (it is malformed, has the wrong shape or breaks a rule), and a message whose retries are used up, is copied there before it is acknowledged. If the copy cannot be published, the consumer answers "again" and the message is not lost.
- **`@ordered`** asks for one total order across keys, not only per key. The Kafka adapter sends every message to partition 0, and the RabbitMQ adapter declares the queue with a single active consumer. This gives up parallel consumers.

Without `@retry`, a handler that throws is called again by the broker's own policy, without bound: one bad message can block its partition. `veld check` warns (`W1003`) about the other half: `@retry` with no `@deadLetter`, where a message whose retries are used up is acknowledged and gone.

**The dead-letter copy** is the original message with five members added: `veldreason` (`malformed`, `shape`, `rule` or `handler`), `veldgroup`, `veldattempts` and, when there are any, `veldissues` and `veldviolations`. Everything else is kept, so a copy published to the topic again is a valid message. **Nothing of the handler's error is copied**: an error text is yours and may hold what must not be stored. Reading and replaying a dead-letter topic is the broker's job, with the broker's tools.

**The inbox.** Delivery is at least once on every broker. The consumer takes an optional **inbox**, an interface you implement over your own store:

```text
handle(source, id, run) -> runs `run` and records (source, id), or does nothing when the pair is already recorded
```

An implementation that records the pair in the same transaction as the handler's own writes prevents a duplicated business effect. One that cannot share a transaction narrows the window and does not close it. Veld generates the interface (`Inbox`) and a memory implementation for tests (`MemoryInbox`), nothing else. A message the inbox skipped is acknowledged like a handled one and reaches no hook.

`expect Fulfilment.reserve called once` in an example says the event is delivered twice and the handler runs once. Offline the reference gives every subscription an inbox, so `called once` holds where `called` holds; live, the test handler delivers the message twice.

## 9. Brokers

Without any option a server gets the memory transport only. To use a broker, add the option to the server target:

```toml
[server.options]
messaging = "kafka"                  # or "rabbitmq", or ["kafka", "rabbitmq"]
```

An unknown value is `E0802`, and so is the option on a target none of whose services publishes or subscribes. The adapter is one generated file that implements `Transport` and is the only generated file that imports the broker's library, and the generated manifest names that library only when you choose the adapter. This is the one dependency generated code is allowed: a framework adapter for what you chose.

| | Kafka | RabbitMQ |
|---|---|---|
| Node | `KafkaTransport`, with `kafkajs` | `RabbitMqTransport`, with `amqplib` |
| Java (JDK server and Spring) | `KafkaTransport`, with `org.apache.kafka:kafka-clients` | `RabbitMqTransport`, with `com.rabbitmq:amqp-client` |
| Rust | `KafkaTransport`, with `rdkafka` (it builds a C library: you need `cmake` and a C and C++ compiler) | `RabbitMqTransport`, with `lapin` |

**You configure the connection.** Addresses, TLS and credentials are in neither the contract nor `veld.toml`. You give the adapter a client of the library, configured as you like: a `Kafka` instance (Node), a map of client properties (Java), a `ClientConfig` (Rust), and for RabbitMQ an open AMQP connection in all three.

```ts
import { Kafka } from 'kafkajs';
import { KafkaTransport, subscribeNotificationsEvents } from './generated';

const kafka = new Kafka({ clientId: 'notifications', brokers: ['localhost:9092'] });
const transport = new KafkaTransport(kafka);   // only the delivery code changes: the rest is as in section 4

await subscribeNotificationsEvents(transport, handlers, { inbox });
// ...
await transport.close();                       // you close the Kafka client yourself
```

```java
Transport transport = new KafkaTransport(Map.of("bootstrap.servers", "localhost:9092"));
```

```rust
let mut config = rdkafka::ClientConfig::new();
config.set("bootstrap.servers", "localhost:9092");
let transport = KafkaTransport::new(config);
```

The adapters differ because the brokers differ. This is what the contract means on each, and what a contract asks for that a broker cannot give is refused with `E0801` at the line that asks:

| | Memory | Kafka | RabbitMQ |
|---|---|---|---|
| A topic is | a name in the process | a topic the adapter **does not create** | a durable `fanout` exchange the adapter declares |
| A group is | subscribers that share the name | a consumer group | the consumers of the durable queue `<topic>.<group>`, declared and bound by the adapter |
| The key becomes | a field of the message | the record key | the routing key |
| Order per key | publish order | within a partition | only while the queue has one active consumer |
| `publish` completes | when queued | when all in-sync replicas have it | when the broker confirmed it (waits at most 30 seconds, `publishTimeoutMs`) |
| A message published before a group first subscribed | is dropped | is read: a new group starts at the earliest offset | is dropped: no queue was bound |
| A failed handler | delivered again at once | not committed, delivered again after a delay | not acknowledged, delivered again after a delay |

Both adapters redeliver a message the handler failed after a delay (1 second, doubling up to 30 seconds, `redelivery`) and take nothing else of that partition or queue meanwhile. `attempt` counts the deliveries by this consumer since it started; after a restart it starts at 1 again. The consumers of one group must be copies of one generated service, so of one target: two targets in one group are not supported. Two targets on one topic, each in its own group, is the ordinary case.

**Starting the brokers for local work.** The broker tests of the repository use these two commands (`tests/toolchain/brokers/README.md`):

```bash
# Kafka (KRaft, one node). The advertised listener must be what your program connects to.
docker run -d --rm --name veld-kafka -p 9092:9092 apache/kafka-native:3.9.0

# RabbitMQ, with the management plugin on port 15672 for looking at queues and exchanges.
docker run -d --rm --name veld-rabbitmq -p 5672:5672 -p 15672:15672 rabbitmq:4-management-alpine
```

Kafka is then at `localhost:9092` and RabbitMQ at `amqp://guest:guest@localhost:5672`. `apache/kafka-native` creates topics automatically; against a real cluster create the topic first, because the adapter will not. **The adapters have not been run against a broker.** The tests that do so are written, run only when `VELD_KAFKA` and `VELD_RABBITMQ` name a broker, and have never been started. The one run that matters for a team, a Node producer and a Java consumer on one topic with only `messaging` changed, is not written yet.

Another broker needs no change to Veld: implement `Transport` yourself (section 11) and give it to the publisher and subscriber.

## 10. Sending an event from a state change: `emits` and the outbox

A service that changes state and then publishes has two writes that can disagree: the row changed and the process died before the event left. `emits` says which event is part of a move, and the generated server helps you write the event in the same unit of work as the change:

```veld
event BookingPaid {
  bookingId: uuid
  amount: decimal

  rule positive: amount >= 0
}

event BookingCancelled {
  bookingId: uuid
  reason?: string
}

@topic("shop.bookings.v1")
channel BookingEvents {
  carries BookingPaid, BookingCancelled
  key bookingId
}

enum Status {
  pending,
  paid,
  cancelled,

  flow pending -> paid emits BookingPaid
  flow pending -> cancelled emits BookingCancelled
  flow paid -> cancelled
  final cancelled
}

model Booking {
  id: uuid
  status: Status
  total: decimal
}

@auth(none)
service Bookings at "/bookings" {
  publishes BookingEvents

  /// Pays for a booking. The move writes BookingPaid.
  post "/{id}/pay" pay(id: uuid) -> 200 Booking {
    fact booking: Booking = id
    transition booking.status: pending -> paid
  }
}

example "paying a pending booking writes BookingPaid" {
  given booking = { status: .pending }
  pay()
    returns { status: .paid }
    -> ok
  expect emitted BookingPaid
}
```

- `emits Event` stands on a `flow` with one edge. **Every endpoint whose `transition` takes that edge must belong to a service that publishes a channel which carries the event** (`E1011` otherwise).
- The handler of such an endpoint receives `emit`, next to the facts and the `transition`: one typed function per event the move emits (`emit.bookingPaid(event)`). Calling it checks the event like a publisher does (shape, rules, key) and writes the bytes to the **outbox**. **Nothing is sent to a broker.**
- The outbox is an interface you implement over your own store: `save(topic, key, bytes)` for the handler, and `pending(limit)` and `done(entry)` for the relay. `MemoryOutbox` is generated for tests. The server's hooks require `outbox`, so a server without one does not compile or does not start.
- **The server checks the handler.** After a success of such an endpoint the right events must have been written exactly once: the events of the edge the request actually took (`pending -> cancelled` is not `paid -> cancelled`). A missing event, an event twice and an event the edge does not emit each answer `500 Internal` and go to `onError`, so the state change cannot go out without its event unnoticed. A handler that answers a declared error need not write.
- **The relay** reads pending entries and publishes them: `runBookingsOutboxRelay(outbox, transport, options)` in Node, `BookingsOutboxRelay.run(outbox, transport)` in Java, `run_bookings_outbox_relay(&outbox, &transport, &options)` in Rust. It takes up to `limit` (100) entries in the order `pending` gave them, publishes each with the options of its channel, calls `done` after the transport accepted it, stops at the first failure and answers how many it sent. You run it in a loop or from a job, in this process or another one.
- **A relay can publish an entry twice**, because it can stop between the publish and `done`. That is why delivery is at least once and a consumer needs the inbox of section 8.

```ts
// the handler of `pay`: the writes of the row and of the outbox must be one transaction
async pay({ id, transition, emit }) {
  return db.transaction(async () => {
    const booking = await moveConditionally(id, transition);          // UPDATE ... WHERE status = 'pending'
    await emit.bookingPaid({ bookingId: id, amount: booking.total }); // outbox.save(...), same transaction
    return booking;
  });
},
```

**The outbox protects the change only when your implementation of `save` shares the transaction of the handler's own writes.** An outbox in another database, or one that writes after the commit, closes nothing. Veld cannot check that, and says so: it generates the interface and the memory implementation, and the guarantee is the one your store gives.

A call example of such an endpoint with `returns` may say `expect emitted BookingPaid` or `expect not emitted`. The reference evaluator does not run handlers, so these lines are checked **live only**: the test handler gives every request a memory outbox and answers with the header `Veld-Test-Emitted` (the names of the events written, in order; absent when none), and `veld test --live` compares it. Offline, such an example passes its outcome and is reported as `skip` with the reason.

## 11. Transports

The generated code depends on three things only:

```text
publish(topic, key or none, bytes, options?)
subscribe(topic, group, deliver, options?) -> handle      deliver answers "done" or "again"
message = { key or none, bytes, attempt }
options = { ordered, deadLetter }                         both false when absent
```

`options` are the channel's `@ordered` and `@deadLetter`; the memory transport ignores them, and a transport that cannot give `ordered` must fail the call instead of ignoring it. A transport written before phase E2 without the last argument still fits.

## 12. Live event examples

`veld test --live` also runs event examples. A server built with `testing = true` that has subscriptions answers `POST /__veld/test/event` and lists its topics in `GET /__veld/test`. For each event example `veld test` builds the message with the reference encoder, sends it to the test handler (twice, when the example says `called once`), and compares what happened: whether the event was handled, ignored or rejected and why, which handlers ran, and the rule violations. The handlers of your application are not called; the test handler counts. The generated consumer checks the constraints of an event (`@min`, `@pattern`); the reference evaluator does not, so offline an example that expects `rejected` only because of a constraint is reported as `skip ... (live only)`, and the live run is where it is exercised. More in [testing with examples](testing.md). As everywhere, the test handler must never be mounted in production.

## 13. Changing events

`veld diff` judges a change to an event stream for both sides: consumers generated from the old contract, and consumers generated from the new one that read old messages.

| Change | Result |
|---|---|
| A new event, a new channel, an event added to a channel, a new `publishes` line, a new subscription, a new `on` line | compatible |
| An optional field, or one with a default, is added | compatible |
| A required field without a default is added, a required field is removed, a field's type changes, a field becomes required or stops being required, a constraint is tightened | breaking |
| An optional field is removed, a constraint is loosened | possibly breaking |
| A rule on an event is added, removed or changed | possibly breaking: a consumer with another rules digest stops checking rules |
| An event is removed from a channel; the topic or the key of a channel changes | breaking |
| A `publishes` line or a subscription goes away or changes group or handler | possibly breaking |
| A flow gains `emits` | compatible |
| A flow loses `emits`, or emits another event | possibly breaking |
| A transition keeps sending an event and its channel's topic or key changes | breaking |

A model, an enum or a union that an event reaches is a type of the stream and is judged like the fields of the event.

The three annotations of section 8 change no byte on the wire. `@retry` added with `@deadLetter` is compatible, and without it possibly breaking, because a message that used to be redelivered is now gone after its retries. `@retry` removed, `@deadLetter` removed, `@ordered` added or removed, and a lower `max` without `@deadLetter` are possibly breaking; a higher `max`, a changed `backoff` and `@deadLetter` added are compatible.

"Possibly breaking" fails `veld diff --strict` and stops `veld generate` until you pass `--accept-breaking`. The tool does not tell you which side a change hurts; read these yourself.

## 14. `veld export asyncapi`

```bash
veld export asyncapi -o asyncapi.json
veld export asyncapi --service Bookings
```

It writes an AsyncAPI 3.0.0 document as JSON, like `veld export openapi`: the channels (the topic is the `address`), a message for each carried event whose payload is the CloudEvents envelope with the event's schema as its `data`, and one operation per `publishes` line (`send`) and per subscription (`receive`). `@retry`, `@deadLetter`, `@ordered`, the key and the event signatures appear as `x-veld-*` extensions. The output is deterministic and no servers are listed: the broker is yours. A workspace with no channel is `E0803`. The file is yours; `veld export` refuses to overwrite a different file without `--force`.

**The export has not been validated with an AsyncAPI parser.** The spec marks the points that were written from memory of the AsyncAPI text; check the document with your own tooling before you publish it.

## What is not done

- A run of the broker adapters against real brokers, including the cross-language run of section 9: `tests/toolchain/brokers` has a program per language and broker, and none that mixes two languages.
- A counter for ignored messages: the spec says they are counted, and the generated consumer has no hook for them.
- The test handler tells you the outcome, not the dead-letter copy: `deadLetters` is read and not compared.
- `examples/microservices` has no events yet.
