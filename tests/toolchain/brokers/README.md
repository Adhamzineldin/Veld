# Broker tests

Toolchain tests of the broker adapters of events phase E2 (`spec/events.md` section 10.7). Each
target has a program that drives its generated adapter through the rows of the matrix of
section 10.1 against a real broker: publish and consume, the key, the order per key, a handler
that fails and is delivered again, `@ordered`, the dead-letter topic, a message published before
the group subscribed, two consumers of one group, `close()`, and (Kafka) a delivery that outlives
the session. Every topic, queue and group name is new for each run, so the brokers can stay up
between runs.

The tests run only when the broker is named by an environment variable. Without it they are
skipped; with `VELD_REQUIRE_BROKERS=1` a missing variable is a failure.

| Variable | Value | Broker |
|---|---|---|
| `VELD_KAFKA` | bootstrap servers, `localhost:9092` | Kafka |
| `VELD_RABBITMQ` | an AMQP URL, `amqp://guest:guest@localhost:5672` | RabbitMQ |
| `VELD_REQUIRE_BROKERS` | `1` makes a missing variable a failure | both |

## Starting the brokers

```bash
# Kafka (KRaft, one node). The advertised listener must be what the test process connects to.
docker run -d --rm --name veld-kafka -p 9092:9092 apache/kafka-native:3.9.0

# RabbitMQ, with the management plugin (port 15672) for looking at queues and exchanges.
docker run -d --rm --name veld-rabbitmq -p 5672:5672 -p 15672:15672 rabbitmq:4-management-alpine

export VELD_KAFKA=localhost:9092
export VELD_RABBITMQ=amqp://guest:guest@localhost:5672
export VELD_REQUIRE_BROKERS=1
```

`apache/kafka-native:3.9.0` starts with a listener on `localhost:9092` and creates topics
automatically; the Kafka test creates its own topics with the admin client anyway, because the
adapter creates nothing. A topic that the test creates has two or three partitions.

## Node (`crates/emitters/node`)

| | |
|---|---|
| Programs | `tests/toolchain/ts/events_kafka.ts` (`kafkajs` 2.2.4) and `events_rabbitmq.ts` (`amqplib` 2.4.2) |
| Runner | `cargo test -p veld-emit-node --test brokers` |
| Generated with | `messaging = ["kafka", "rabbitmq"]` on `tests/events/delivery.veld`, compiled with `tsc --strict` for `es2020` and `es2022` |

The adapters are always compiled, with the Node types, even when no broker is named. The
programs print `events kafka ok` and `events rabbitmq ok` when every row holds. The Kafka program
takes about 40 seconds (one row keeps a delivery running for nine seconds, longer than the
smallest session timeout of the broker).

## Java (`crates/emitters/java`)

| | |
|---|---|
| Programs | `tests/toolchain/java/brokers/EventsKafka.java` (`kafka-clients` 4.1.2) and `EventsRabbitmq.java` (`amqp-client` 5.27.1) |
| Runner | `cargo test -p veld-emit-java --test brokers` |
| Generated with | `messaging = ["kafka", "rabbitmq"]` on `tests/events/delivery.veld`, compiled with `javac --release 17 -Xlint:all -Werror` |

The Java target writes no build file, so the jars come from `~/.m2/repository` (`kafka-clients`
4.1.2, `amqp-client` 5.27.1 and `slf4j-api` 2.0.17) or from `VELD_KAFKA_CLIENTS_JAR`,
`VELD_AMQP_CLIENT_JAR` and `VELD_SLF4J_JAR`; to fetch them with Maven:
`mvn dependency:get -Dartifact=org.apache.kafka:kafka-clients:4.1.2` (and the other two). `amqp-client`
5.27 also needs Netty 4.2 at run time (`netty-transport`, `netty-codec` and `netty-handler` and what they
need): the newest 4.2 release in `~/.m2/repository/io/netty`, or a folder of those jars in `VELD_NETTY_DIR`. The adapters
and both programs are always compiled with the jars, even when no broker runs; without the jars the
tests are skipped unless `VELD_REQUIRE_TOOLCHAINS=1`. The programs print `events kafka ok` and
`events rabbitmq ok`. The Kafka program takes about 40 seconds (one row keeps a delivery running for
nine seconds, longer than the session timeout of 6 seconds that it sets).

## Rust

| | |
|---|---|
| Programs | `tests/toolchain/rust/brokers/kafka.rs` (`rdkafka` 0.38, librdkafka built by `cmake-build`) and `rabbitmq.rs` (`lapin` 4.13) |
| Runner | `cargo test -p veld-emit-rust --test brokers` |
| Generated with | `messaging = ["kafka", "rabbitmq"]` on `tests/events/delivery.veld`, whose topic is renamed for every run (the programs read it from `VELD_TOPIC`) |

The generated crate and the programs are always built (`cargo build`, and `clippy -D warnings` on the
generated crate), even when no broker is named; the first build compiles librdkafka and needs
`cmake`, a C and a C++ compiler (nothing else: the adapter is built without `libz`, `zstd` and
`ssl`). A program runs when its variable is set and prints `kafka ok` or `rabbitmq ok`; without
the variable it prints `SKIPPED`, and with `VELD_REQUIRE_BROKERS=1` it fails. The Kafka program
takes about 50 seconds: one row keeps a delivery running for nine seconds with
`max.poll.interval.ms` at six, then waits ten seconds for the commit.

## Across languages (`crates/emitters/java/tests/cross_brokers.rs`)

| | |
|---|---|
| Programs | `tests/toolchain/cross/node/cross.ts` (`kafkajs`, `amqplib`), `tests/toolchain/cross/java/Cross.java` (`kafka-clients`, `amqp-client`) and `tests/toolchain/cross/rust/cross.rs` (`rdkafka`, `lapin`); each has a `sender` and a `receiver` role |
| Contract | `tests/toolchain/cross/cross.veld`, compiled as the package `bookings`, file `t.veld`; `@@RUN@@` in its topics and groups is replaced by a name of the run |
| Runner | `cargo test -p veld-emit-java --test cross_brokers` (the Java crate has `veld-emit-rust` as a dev-dependency to generate the Rust side) |
| Needs | the Java, Node and Rust tool chains of the other broker tests (`javac`, the client jars, `node`, `npm ci` in `tests/toolchain/ts`, `cargo` with `cmake` and a C/C++ compiler for librdkafka) and the brokers named by `VELD_KAFKA` and `VELD_RABBITMQ` |

Every other test above publishes and consumes with one language. This one generates the publisher
for one language and the subscriber for another, from the same contract, and puts a real broker
between them, for every ordered pair of the three languages and both brokers:

| Wave | Channel `CrossA` | Channel `CrossB` |
|---|---|---|
| 1 | Node -> Java | Java -> Node |
| 2 | Node -> Rust | Rust -> Node |
| 3 | Java -> Rust | Rust -> Java |

That is six rows on Kafka and six on RabbitMQ. A wave has a run name (and so topics and groups) of
its own and builds only its two languages, because a group that has read a topic once would start
after its committed offsets in the next row. The two directions of a wave run side by side, and so
do the two brokers; the waves run one after the other. The Rust side is a generated crate and a
harness crate built with `cargo build` into `VELD_RUST_TARGET` (the folder of the other Rust tests,
so librdkafka is built once); its binary is copied away and run directly, so a kill reaches it. The
test starts the receiver, waits for its `READY`, runs the sender, and compares:

- every event the receiver decoded, as canonical JSON (RFC 8785), with the value that was sent: a
  decimal, a datetime with milliseconds, a `long` above 2^53, an enum, an optional field present,
  empty and absent, a nested list and non-ASCII strings;
- the metadata `id`, `source`, `type`, `time` and the key (`subject`) with what the sender's
  publisher returned, and `attempt` 1; no message with another signature or rules digest than the
  receiver's own (no contract mismatch); and the same `type` in every row;
- three dead-letter copies, exactly (`spec/events.md` section 10.5, goldens in
  `tests/wire/events/dead-letter.json`), each under the key of its original:
  - `handler`: an event whose handler throws (`@retry(max: 1)`, so two runs): `veldreason`
    `handler`, `veldattempts` 2, `veldgroup`, and the original envelope members and data;
  - `malformed`: bytes that are not an envelope (not UTF-8, not JSON), which the sender writes with
    the broker's own client (`kafkajs`, `kafka-clients`, `rdkafka`; `amqplib`, `amqp-client`,
    `lapin`), past its generated publisher. The copy must be those bytes, byte for byte, with
    nothing added (a message that is not a JSON object has nowhere to hold `veld*` members);
  - `shape`: an envelope of the right event type whose data lacks the required field `customer`,
    written the same way. The copy must be, byte for byte, the canonical JSON of that envelope plus
    `veldreason` `shape`, `veldgroup`, `veldattempts` 0 (a rejected message is not retried) and
    `veldissues` (`[{"code":"required","message":"is required","path":"$.customer"}]` as text);
  - neither raw message reaches a handler: the count of decoded events is still exact;
- on Kafka, the partition of every key (the twelve events and the two raw messages, six partitions,
  read back by a plain consumer), which must be the one of the Java client's `murmur2` partitioner,
  computed in the test, whichever language published.

Every wait has a limit: a program that is not ready, or not finished, after two minutes is killed
and the test fails with its output (the Rust build has 45 minutes, for the first librdkafka build).
About 75 seconds with both brokers once the Rust side is built. Without `VELD_KAFKA` or
`VELD_RABBITMQ` the part of that broker is skipped; with `VELD_REQUIRE_BROKERS=1` it fails instead.
