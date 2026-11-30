//! The Rust half of the cross-language broker test (crates/emitters/java/tests/cross_brokers.rs).
//!
//!   cross sender   <kafka|rabbitmq> <a|b> <events.json>
//!   cross receiver <kafka|rabbitmq> <a|b> <events.json>
//!
//! The same two roles, and the same lines on stdout, as `node/cross.ts` and `java/Cross.java`:
//! the sender publishes the events of the file through the generated `SenderPublisher` and prints
//! `SENT {..}` for each; the receiver subscribes with the generated handlers, prints `READY`, then
//! `EVENT {..}` (metadata and the canonical text of the decoded value), `MISMATCH {..}`,
//! `DEAD {key, hex}` (each copy on the dead-letter destination, its bytes in hex), on Kafka `PARTITIONS {..}`, and `DONE`.
//! After the events the sender writes two messages that the generated publisher would never
//! produce, straight to the topic or exchange with the broker's own client (`rdkafka`, `lapin`):
//! bytes that are not an envelope and an envelope whose data lacks a required field, one line
//! `RAW {kind, key, hex}` for each.
//! The topic names are in the generated code, which the test makes new for each run.
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cross_server::adapters::kafka::{KafkaTransport, Redelivery as KafkaRedelivery};
use cross_server::adapters::rabbitmq::{RabbitMqTransport, Redelivery as RabbitRedelivery};
use cross_server::bookings::receiver_a_events::{ReceiverAEventHandlers, subscribe_receiver_a_events};
use cross_server::bookings::receiver_b_events::{ReceiverBEventHandlers, subscribe_receiver_b_events};
use cross_server::bookings::sender_events::create_sender_publisher;
use cross_server::bookings::t::InvoiceSettled;
use cross_server::veld::canonical::canonical;
use cross_server::veld::events::{ChannelOptions, ConsumerOptions, Deliver, EventMeta, Outcome, PublisherOptions, Transport};
use cross_server::veld::{Error, VeldDecl};
use lapin::options::{BasicPublishOptions, ConfirmSelectOptions, ExchangeDeclareOptions};
use lapin::types::FieldTable;
use lapin::{BasicProperties, Connection, ConnectionProperties, ExchangeKind};
use rdkafka::message::{Header, OwnedHeaders};
use rdkafka::producer::{FutureProducer, FutureRecord};
use rdkafka::util::Timeout;
use rdkafka::admin::{AdminClient, AdminOptions, NewTopic, TopicReplication};
use rdkafka::client::DefaultClientContext;
use rdkafka::consumer::{Consumer, StreamConsumer};
use rdkafka::{ClientConfig, Message};
use serde_json::{Map, Value, json};

const CONTENT_TYPE: &str = "application/cloudevents+json; charset=UTF-8";
/// Not UTF-8 and not JSON: "not an envelope " and the bytes ff fe 7b.
const MALFORMED: &[u8] = b"not an envelope \xff\xfe{";

/// The keys of the two raw messages (the events use `...1000` to `...100b`).
fn key(i: usize) -> String {
    format!("5d2b3a0e-1c11-4a52-8d0f-{:012x}", 0x1000 + i)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn say(tag: &str, value: Option<&Value>) {
    match value {
        Some(v) => println!("{tag} {v}"),
        None => println!("{tag}"),
    }
}

enum Broker {
    Kafka { transport: Arc<KafkaTransport>, servers: String },
    Rabbit { transport: Arc<RabbitMqTransport>, connection: Arc<Connection> },
}

fn kafka_config(servers: &str) -> ClientConfig {
    let mut c = ClientConfig::new();
    c.set("bootstrap.servers", servers);
    c
}

impl Broker {
    async fn open(name: &str) -> Result<Broker, String> {
        if name == "kafka" {
            let servers = std::env::var("VELD_KAFKA").unwrap_or_default();
            if servers.is_empty() {
                return Err("VELD_KAFKA names no broker".into());
            }
            let transport = KafkaTransport::new(kafka_config(&servers)).redelivery(KafkaRedelivery { initial_ms: 50, max_ms: 400 });
            Ok(Broker::Kafka { transport: Arc::new(transport), servers })
        } else {
            let url = std::env::var("VELD_RABBITMQ").unwrap_or_default();
            if url.is_empty() {
                return Err("VELD_RABBITMQ holds no AMQP URL".into());
            }
            let connection = Arc::new(Connection::connect(&url, ConnectionProperties::default()).await.map_err(|e| e.to_string())?);
            let transport = RabbitMqTransport::with_redelivery(connection.clone(), RabbitRedelivery { initial_ms: 50, max_ms: 400 });
            Ok(Broker::Rabbit { transport: Arc::new(transport), connection })
        }
    }

    fn transport(&self) -> Arc<dyn Transport> {
        match self {
            Broker::Kafka { transport, .. } => transport.clone(),
            Broker::Rabbit { transport, .. } => transport.clone(),
        }
    }

    /// The topics of the generated channels (and their dead-letter topics) must exist before use on Kafka.
    async fn prepare(&self, topics: &[String]) -> Result<(), String> {
        let Broker::Kafka { servers, .. } = self else { return Ok(()) };
        let admin: AdminClient<DefaultClientContext> = kafka_config(servers).create().map_err(|e| e.to_string())?;
        // Six partitions: twelve keys must not all land in one. A topic that exists is left as it is.
        let new: Vec<NewTopic<'_>> = topics.iter().map(|t| NewTopic::new(t, 6, TopicReplication::Fixed(1))).collect();
        for result in admin.create_topics(&new, &AdminOptions::new()).await.map_err(|e| e.to_string())? {
            if let Err((topic, code)) = result {
                if code != rdkafka::types::RDKafkaErrorCode::TopicAlreadyExists {
                    return Err(format!("cannot create {topic}: {code}"));
                }
            }
        }
        Ok(())
    }

    /// The partition of every key of `topic` as a plain consumer reads it; `None` where the broker has none.
    async fn partitions(&self, topic: &str, count: usize) -> Result<Option<Value>, String> {
        let Broker::Kafka { servers, .. } = self else { return Ok(None) };
        let consumer: StreamConsumer = kafka_config(servers)
            .set("group.id", format!("veld-cross-raw-{}-{}", std::process::id(), chrono_free_stamp()))
            .set("auto.offset.reset", "earliest")
            .set("enable.auto.commit", "false")
            .create()
            .map_err(|e| e.to_string())?;
        consumer.subscribe(&[topic]).map_err(|e| e.to_string())?;
        let mut seen = Map::new();
        let end = Instant::now() + Duration::from_secs(30);
        while seen.len() < count {
            let left = end.saturating_duration_since(Instant::now());
            let m = tokio::time::timeout(left, consumer.recv()).await.map_err(|_| format!("{} of {count} raw records of {topic}", seen.len()))?.map_err(|e| e.to_string())?;
            let key = m.key().map(|k| String::from_utf8_lossy(k).into_owned()).unwrap_or_default();
            seen.insert(key, json!(m.partition()));
        }
        Ok(Some(Value::Object(seen)))
    }

    /// Writes exact bytes to the topic (the exchange, on RabbitMQ) with the key, past the generated publisher.
    async fn raw(&self, topic: &str, key: &str, bytes: &[u8]) -> Result<(), String> {
        match self {
            Broker::Kafka { servers, .. } => {
                let producer: FutureProducer = kafka_config(servers).set("partitioner", "murmur2_random").create().map_err(|e| e.to_string())?;
                let headers = OwnedHeaders::new().insert(Header { key: "content-type", value: Some(CONTENT_TYPE) });
                let record: FutureRecord<'_, str, [u8]> = FutureRecord::to(topic).key(key).payload(bytes).headers(headers);
                producer.send(record, Timeout::After(Duration::from_secs(30))).await.map(|_| ()).map_err(|(e, _)| e.to_string())
            }
            Broker::Rabbit { connection, .. } => {
                let channel = connection.create_channel().await.map_err(|e| e.to_string())?;
                channel.confirm_select(ConfirmSelectOptions::default()).await.map_err(|e| e.to_string())?;
                let options = ExchangeDeclareOptions { durable: true, ..ExchangeDeclareOptions::default() };
                channel.exchange_declare(topic.into(), ExchangeKind::Fanout, options, FieldTable::default()).await.map_err(|e| e.to_string())?;
                let properties = BasicProperties::default().with_content_type(CONTENT_TYPE.into()).with_delivery_mode(2);
                let wait = Duration::from_secs(30);
                let publish = async {
                    channel.basic_publish(topic.into(), key.into(), BasicPublishOptions::default(), bytes, properties).await?.await.map(|_| ())
                };
                tokio::time::timeout(wait, publish).await.map_err(|_| "the broker did not confirm the raw message".to_string())?.map_err(|e| e.to_string())?;
                channel.close(200, "done".into()).await.map_err(|e| e.to_string())
            }
        }
    }

    async fn close(&self) -> Result<(), String> {
        match self {
            Broker::Kafka { transport, .. } => transport.close().await,
            Broker::Rabbit { transport, connection } => {
                transport.close().await;
                connection.close(200, "done".into()).await.map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
}

fn chrono_free_stamp() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
}

/// The events of the file (wire form) and as the typed values the generated publisher takes.
fn load(path: &str) -> Result<(Vec<Value>, Vec<InvoiceSettled>), String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let wire: Vec<Value> = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let typed = wire
        .iter()
        .map(|w| serde_json::from_value(InvoiceSettled::schema().from_wire(w, false)).map_err(|e| e.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((wire, typed))
}

async fn sender(broker: &Broker, channel: &str, events: &[InvoiceSettled], first_wire: &Value) -> Result<(), String> {
    let publisher = create_sender_publisher(broker.transport(), PublisherOptions::new());
    let mut first: Option<Value> = None;
    for event in events {
        let sent = if channel == "a" { publisher.cross_a().invoice_settled(event).await } else { publisher.cross_b().invoice_settled(event).await };
        let sent = sent.map_err(|e| format!("publish: {e:?}"))?;
        let mut line = json!({ "id": sent.id, "source": sent.source, "type": sent.r#type, "time": sent.time });
        if let Some(subject) = sent.subject {
            line["subject"] = json!(subject);
        }
        say("SENT", Some(&line));
        first.get_or_insert(line);
    }
    let first = first.ok_or("no events to send")?;
    let run = std::env::var("VELD_CROSS_RUN").unwrap_or_default();
    if run.is_empty() {
        return Err("VELD_CROSS_RUN is not set".into());
    }
    let topic = format!("veld.cross.{run}.{channel}");
    // Bytes that are not an envelope: the consumer rejects them as `malformed` and copies them as they are.
    broker.raw(&topic, &key(100), MALFORMED).await?;
    say("RAW", Some(&json!({ "kind": "malformed", "key": key(100), "hex": hex(MALFORMED) })));
    // An envelope of the right event whose data lacks the required `customer`: rejected as `shape`.
    let mut data = first_wire.as_object().cloned().ok_or("the first event is not an object")?;
    data.remove("customer");
    let envelope = json!({
        "specversion": "1.0", "id": "cross-shape-1", "source": first["source"], "type": first["type"], "subject": key(101),
        "time": first["time"], "datacontenttype": "application/json", "data": data,
    });
    let bytes = serde_json::to_vec(&envelope).map_err(|e| e.to_string())?;
    broker.raw(&topic, &key(101), &bytes).await?;
    say("RAW", Some(&json!({ "kind": "shape", "key": key(101), "hex": hex(&bytes) })));
    Ok(())
}

#[derive(Default)]
struct Handlers {
    lines: Mutex<Vec<Value>>,
    handled: AtomicUsize,
}

impl Handlers {
    fn settled(&self, event: InvoiceSettled, meta: EventMeta) -> Result<(), Error> {
        if event.memo.as_deref() == Some("boom") {
            return Err(Error::other("the handler refuses this one"));
        }
        let typed = serde_json::to_value(&event).map_err(Error::other)?;
        let wire = InvoiceSettled::schema().to_wire(&typed, false, false);
        let mut m = json!({ "id": meta.id, "source": meta.source, "type": meta.r#type, "attempt": meta.attempt });
        if let Some(subject) = meta.subject {
            m["subject"] = json!(subject);
        }
        if let Some(time) = meta.time {
            m["time"] = json!(time);
        }
        if let Ok(mut lines) = self.lines.lock() {
            lines.push(json!({ "meta": m, "canonical": canonical(&wire) }));
        }
        self.handled.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

struct HandlersA(Arc<Handlers>);
struct HandlersB(Arc<Handlers>);

impl ReceiverAEventHandlers for HandlersA {
    fn settled(&self, event: InvoiceSettled, meta: EventMeta) -> impl std::future::Future<Output = Result<(), Error>> + Send {
        std::future::ready(self.0.settled(event, meta))
    }
}

impl ReceiverBEventHandlers for HandlersB {
    fn settled(&self, event: InvoiceSettled, meta: EventMeta) -> impl std::future::Future<Output = Result<(), Error>> + Send {
        std::future::ready(self.0.settled(event, meta))
    }
}

async fn receiver(broker: &Broker, channel: &str, events: &[InvoiceSettled]) -> Result<(), String> {
    let run = std::env::var("VELD_CROSS_RUN").unwrap_or_default();
    if run.is_empty() {
        return Err("VELD_CROSS_RUN is not set".into());
    }
    let topic = format!("veld.cross.{run}.{channel}");
    let dlq = format!("{topic}.dlq");
    broker.prepare(&[topic.clone(), dlq.clone()]).await?;
    let expected = events.iter().filter(|e| e.memo.as_deref() != Some("boom")).count();
    // The handler's copy, the malformed message and the shape message of the sender.
    let want_copies = events.len() - expected + 2;
    let handlers = Arc::new(Handlers::default());
    let copies: Arc<Mutex<Vec<Value>>> = Arc::default();
    let mismatches: Arc<Mutex<Vec<Value>>> = Arc::default();
    let sink = copies.clone();
    let deliver: Deliver = Arc::new(move |m| {
        if let Ok(mut all) = sink.lock() {
            let mut copy = Map::new();
            copy.insert("hex".into(), json!(hex(&m.bytes)));
            if let Some(key) = m.key {
                copy.insert("key".into(), json!(key));
            }
            all.push(Value::Object(copy));
        }
        Box::pin(std::future::ready(Outcome::Done))
    });
    let transport = broker.transport();
    let group = format!("cross-dlq-reader-{run}-{channel}");
    let dead = transport.subscribe(&dlq, &group, deliver, ChannelOptions::NONE).await.map_err(|e| format!("{e:?}"))?;
    // A consumer calls this when the signature or the rules digest of a message is not its own:
    // the other language's publisher is built from the same contract, so there are none.
    let seen = mismatches.clone();
    let options = ConsumerOptions::new().on_contract_mismatch(move |m| {
        if let Ok(mut all) = seen.lock() {
            all.push(json!({ "what": format!("{m:?}") }));
        }
    });
    let sub = if channel == "a" {
        subscribe_receiver_a_events(transport.clone(), Arc::new(HandlersA(handlers.clone())), options).await
    } else {
        subscribe_receiver_b_events(transport.clone(), Arc::new(HandlersB(handlers.clone())), options).await
    }
    .map_err(|e| format!("{e:?}"))?;
    say("READY", None);
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        let have = copies.lock().map(|c| c.len()).unwrap_or(0);
        if handlers.handled.load(Ordering::SeqCst) >= expected && have >= want_copies {
            break;
        }
        if Instant::now() > end {
            return Err(format!("timed out waiting for {expected} events and {want_copies} dead letters"));
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let lines = handlers.lines.lock().map(|l| l.clone()).unwrap_or_default();
    for line in &lines {
        say("EVENT", Some(line));
    }
    for m in mismatches.lock().map(|m| m.clone()).unwrap_or_default() {
        say("MISMATCH", Some(&m));
    }
    for copy in copies.lock().map(|c| c.clone()).unwrap_or_default() {
        say("DEAD", Some(&copy));
    }
    if let Some(parts) = broker.partitions(&topic, events.len() + 2).await? {
        say("PARTITIONS", Some(&parts));
    }
    sub.close().await;
    dead.close().await;
    say("DONE", None);
    Ok(())
}

async fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [role, broker_name, channel, events_path] = args.as_slice() else {
        return Err("usage: cross sender|receiver kafka|rabbitmq a|b events.json".into());
    };
    if channel != "a" && channel != "b" {
        return Err("the channel is a or b".into());
    }
    let (wire, events) = load(events_path)?;
    let broker = Broker::open(broker_name).await?;
    let result = if role == "sender" { sender(&broker, channel, &events, wire.first().unwrap_or(&Value::Null)).await } else { receiver(&broker, channel, &events).await };
    let closed = broker.close().await;
    result.and(closed)
}

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
