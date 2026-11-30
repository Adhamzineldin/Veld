package veldtest;

import com.rabbitmq.client.AMQP;
import com.rabbitmq.client.Channel;
import com.rabbitmq.client.Connection;
import com.rabbitmq.client.ConnectionFactory;
import gen.e.adapters.KafkaTransport;
import gen.e.adapters.RabbitMqTransport;
import gen.e.bookings.server.ReceiverAEventHandlers;
import gen.e.bookings.server.ReceiverASubscriber;
import gen.e.bookings.server.ReceiverBEventHandlers;
import gen.e.bookings.server.ReceiverBSubscriber;
import gen.e.bookings.server.SenderPublisher;
import gen.e.bookings.t.InvoiceSettled;
import gen.e.runtime.Events;
import gen.e.runtime.Json;
import gen.e.runtime.Transport;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.time.Duration;
import java.util.ArrayList;
import java.util.HexFormat;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.BooleanSupplier;
import org.apache.kafka.clients.admin.Admin;
import org.apache.kafka.clients.admin.NewTopic;
import org.apache.kafka.clients.consumer.ConsumerConfig;
import org.apache.kafka.clients.consumer.ConsumerRecord;
import org.apache.kafka.clients.consumer.KafkaConsumer;
import org.apache.kafka.clients.producer.KafkaProducer;
import org.apache.kafka.clients.producer.ProducerRecord;
import org.apache.kafka.common.TopicPartition;
import org.apache.kafka.common.errors.TopicExistsException;
import org.apache.kafka.common.serialization.ByteArrayDeserializer;
import org.apache.kafka.common.serialization.ByteArraySerializer;
import org.apache.kafka.common.serialization.StringDeserializer;
import org.apache.kafka.common.serialization.StringSerializer;

/**
 * The Java half of the cross-language broker test (crates/emitters/java/tests/cross_brokers.rs).
 *
 * <pre>
 * java veldtest.Cross sender   kafka|rabbitmq a|b events.json
 * java veldtest.Cross receiver kafka|rabbitmq a|b events.json
 * </pre>
 *
 * The sender publishes the events of the file through the generated {@code SenderPublisher} and a
 * broker adapter, one line {@code SENT {..}} for each (what the publisher returned). Then it
 * writes two messages that the generated publisher would never produce, straight to the topic or
 * exchange with the broker's own client (kafka-clients, amqp-client): bytes that are not an
 * envelope and an envelope whose data lacks a required field, one line
 * {@code RAW {kind, key, hex}} for each. The receiver
 * subscribes with the generated {@code ReceiverSubscriber}, prints {@code READY}, then one line
 * {@code EVENT {..}} for each event it decodes (the metadata and the canonical text of the decoded
 * value), one line {@code MISMATCH {..}} for a message whose signature or rules digest is not its
 * own, one line {@code DEAD {key, hex}} for each copy on the dead-letter destination (its bytes in hex) and, on Kafka,
 * {@code PARTITIONS {..}} (the partition of every key, read back with a consumer of its own); then
 * {@code DONE}. The environment has {@code VELD_CROSS_RUN}, the name the test put into the topics.
 */
public final class Cross {
  private Cross() {}

  private static String bootstrap;

  private static final String CONTENT_TYPE = "application/cloudevents+json; charset=UTF-8";
  /** Not UTF-8 and not JSON: "not an envelope " and the bytes ff fe 7b. */
  private static final String MALFORMED_HEX = "6e6f7420616e20656e76656c6f706520fffe7b";

  /** The keys of the two raw messages (the events use {@code ...1000} to {@code ...100b}). */
  private static String key(int i) {
    return String.format("5d2b3a0e-1c11-4a52-8d0f-%012x", 0x1000 + i);
  }

  /** The broker adapter and what the roles need besides {@link Transport}. */
  private interface Broker extends AutoCloseable {
    Transport transport();

    void prepare(List<String> topics) throws Exception;

    /** The partition of every key of the topic, or null where the broker has none. */
    Map<String, Integer> partitions(String topic, int count) throws Exception;

    /** Writes exact bytes to the topic (the exchange, on RabbitMQ) with the key, past the generated publisher. */
    void raw(String topic, String key, byte[] bytes) throws Exception;

    @Override
    void close() throws java.io.IOException;
  }

  private static void check(boolean ok, String what) {
    if (!ok) {
      throw new IllegalStateException("FAILED: " + what);
    }
  }

  private static void await(String what, BooleanSupplier condition) throws InterruptedException {
    long until = System.nanoTime() + Duration.ofSeconds(60).toNanos();
    while (!condition.getAsBoolean()) {
      check(System.nanoTime() < until, "timed out waiting for " + what);
      Thread.sleep(25);
    }
  }

  private static void say(String tag, Json value) {
    System.out.println(value == null ? tag : tag + " " + value.canonical());
    System.out.flush();
  }

  private static Json text(String s) {
    return Json.of(s);
  }

  private static Json.Obj metaJson(String id, String source, String type, String subject, String time) {
    Json.Builder b = Json.object().put("id", text(id)).put("source", text(source)).put("type", text(type));
    if (subject != null) {
      b.put("subject", text(subject));
    }
    if (time != null) {
      b.put("time", text(time));
    }
    return b.build();
  }

  // -- Kafka ----------------------------------------------------------------------------------

  private static Broker kafka() {
    bootstrap = System.getenv("VELD_KAFKA");
    check(bootstrap != null && !bootstrap.isEmpty(), "VELD_KAFKA names no broker");
    Map<String, Object> properties = new HashMap<>();
    properties.put("bootstrap.servers", bootstrap);
    KafkaTransport transport = new KafkaTransport(properties, new KafkaTransport.Options().redelivery(50, 400));
    return new Broker() {
      @Override
      public Transport transport() {
        return transport;
      }

      @Override
      public void prepare(List<String> topics) throws Exception {
        try (Admin admin = Admin.create(Map.<String, Object>of("bootstrap.servers", bootstrap))) {
          for (String topic : topics) {
            try {
              // Six partitions: twelve keys must not all land in one.
              admin.createTopics(List.of(new NewTopic(topic, 6, (short) 1))).all().get();
            } catch (java.util.concurrent.ExecutionException e) {
              check(e.getCause() instanceof TopicExistsException, "creating " + topic + ": " + e);
            }
          }
        }
      }

      @Override
      public Map<String, Integer> partitions(String topic, int count) {
        Map<String, Object> p = new HashMap<>();
        p.put("bootstrap.servers", bootstrap);
        p.put(ConsumerConfig.KEY_DESERIALIZER_CLASS_CONFIG, StringDeserializer.class.getName());
        p.put(ConsumerConfig.VALUE_DESERIALIZER_CLASS_CONFIG, ByteArrayDeserializer.class.getName());
        p.put(ConsumerConfig.ENABLE_AUTO_COMMIT_CONFIG, false);
        Map<String, Integer> seen = new LinkedHashMap<>();
        try (KafkaConsumer<String, byte[]> consumer = new KafkaConsumer<>(p)) {
          List<TopicPartition> all = new ArrayList<>();
          consumer.partitionsFor(topic).forEach(i -> all.add(new TopicPartition(topic, i.partition())));
          consumer.assign(all);
          consumer.seekToBeginning(all);
          long until = System.nanoTime() + Duration.ofSeconds(30).toNanos();
          while (seen.size() < count && System.nanoTime() < until) {
            for (ConsumerRecord<String, byte[]> r : consumer.poll(Duration.ofMillis(200))) {
              seen.put(r.key() == null ? "" : r.key(), r.partition());
            }
          }
        }
        return seen;
      }

      @Override
      public void raw(String topic, String key, byte[] bytes) throws Exception {
        Map<String, Object> p = new HashMap<>();
        p.put("bootstrap.servers", bootstrap);
        p.put("key.serializer", StringSerializer.class.getName());
        p.put("value.serializer", ByteArraySerializer.class.getName());
        try (KafkaProducer<String, byte[]> producer = new KafkaProducer<>(p)) {
          ProducerRecord<String, byte[]> record = new ProducerRecord<>(topic, key, bytes);
          record.headers().add("content-type", CONTENT_TYPE.getBytes(StandardCharsets.UTF_8));
          producer.send(record).get(30, java.util.concurrent.TimeUnit.SECONDS);
        }
      }

      @Override
      public void close() {
        transport.close();
      }
    };
  }

  // -- RabbitMQ -------------------------------------------------------------------------------

  private static Broker rabbitmq() throws Exception {
    String url = System.getenv("VELD_RABBITMQ");
    check(url != null && !url.isEmpty(), "VELD_RABBITMQ holds no AMQP URL");
    ConnectionFactory factory = new ConnectionFactory();
    factory.setUri(url);
    Connection connection = factory.newConnection();
    RabbitMqTransport transport = new RabbitMqTransport(connection, new RabbitMqTransport.Options().redelivery(50, 400));
    return new Broker() {
      @Override
      public Transport transport() {
        return transport;
      }

      @Override
      public void prepare(List<String> topics) {}

      @Override
      public Map<String, Integer> partitions(String topic, int count) {
        return null;
      }

      @Override
      public void raw(String topic, String key, byte[] bytes) throws Exception {
        try (Channel channel = connection.createChannel()) {
          channel.confirmSelect();
          channel.exchangeDeclare(topic, "fanout", true);
          AMQP.BasicProperties properties =
              new AMQP.BasicProperties.Builder().contentType(CONTENT_TYPE).deliveryMode(2).build();
          channel.basicPublish(topic, key, properties, bytes);
          channel.waitForConfirmsOrDie(30000);
        }
      }

      @Override
      public void close() throws java.io.IOException {
        transport.close();
        connection.close();
      }
    };
  }

  // -- the roles ------------------------------------------------------------------------------

  private static void sender(Broker broker, String channel, List<InvoiceSettled> events, Json.Obj firstWire) throws Exception {
    SenderPublisher publisher = SenderPublisher.create(broker.transport());
    Events.PublishedEvent first = null;
    for (InvoiceSettled event : events) {
      Events.PublishedEvent sent =
          channel.equals("a") ? publisher.crossA().invoiceSettled(event) : publisher.crossB().invoiceSettled(event);
      say("SENT", metaJson(sent.id(), sent.source(), sent.type(), sent.subject(), sent.time()));
      if (first == null) {
        first = sent;
      }
    }
    check(first != null, "no events to send");
    String run = System.getenv("VELD_CROSS_RUN");
    check(run != null && !run.isEmpty(), "VELD_CROSS_RUN is not set");
    String topic = "veld.cross." + run + "." + channel;
    // Bytes that are not an envelope: the consumer rejects them as `malformed` and copies them as they are.
    byte[] malformed = HexFormat.of().parseHex(MALFORMED_HEX);
    broker.raw(topic, key(100), malformed);
    say("RAW", Json.object().put("kind", text("malformed")).put("key", text(key(100))).put("hex", text(HexFormat.of().formatHex(malformed))).build());
    // An envelope of the right event whose data lacks the required `customer`: rejected as `shape`.
    Json.Builder data = Json.object();
    for (Map.Entry<String, Json> member : firstWire.fields().entrySet()) {
      if (!member.getKey().equals("customer")) {
        data.put(member.getKey(), member.getValue());
      }
    }
    Json envelope =
        Json.object()
            .put("specversion", text("1.0"))
            .put("id", text("cross-shape-1"))
            .put("source", text(first.source()))
            .put("type", text(first.type()))
            .put("subject", text(key(101)))
            .put("time", text(first.time()))
            .put("datacontenttype", text("application/json"))
            .put("data", data.build())
            .build();
    byte[] shape = envelope.canonical().getBytes(StandardCharsets.UTF_8);
    broker.raw(topic, key(101), shape);
    say("RAW", Json.object().put("kind", text("shape")).put("key", text(key(101))).put("hex", text(HexFormat.of().formatHex(shape))).build());
  }

  private static void receiver(Broker broker, String channel, List<InvoiceSettled> events) throws Exception {
    String run = System.getenv("VELD_CROSS_RUN");
    check(run != null && !run.isEmpty(), "VELD_CROSS_RUN is not set");
    String topic = "veld.cross." + run + "." + channel;
    broker.prepare(List.of(topic, topic + ".dlq"));
    int expected = (int) events.stream().filter(e -> !"boom".equals(e.memo())).count();
    // The handler's copy, the malformed message and the shape message of the sender.
    int wantCopies = events.size() - expected + 2;
    AtomicInteger handled = new AtomicInteger();
    List<Json> lines = new CopyOnWriteArrayList<>();
    Events.Handler<InvoiceSettled> handler =
        (event, meta) -> {
          if ("boom".equals(event.memo())) {
            throw new IllegalStateException("the handler refuses this one");
          }
          Json.Obj m = metaJson(meta.id(), meta.source(), meta.type(), meta.subject(), meta.time());
          lines.add(Json.object().put("meta", m.with("attempt", Json.of(meta.attempt()))).put("canonical", text(event.veldCanonical())).build());
          handled.incrementAndGet();
        };
    List<Json> mismatches = new CopyOnWriteArrayList<>();
    List<Json> copies = new CopyOnWriteArrayList<>();
    Transport.Subscription dead =
        broker.transport().subscribe(
            topic + ".dlq",
            "cross-dlq-reader-" + run + "-" + channel,
            m -> {
              Json.Builder copy = Json.object().put("hex", text(HexFormat.of().formatHex(m.bytes())));
              if (m.key() != null) {
                copy.put("key", text(m.key()));
              }
              copies.add(copy.build());
              return Transport.Outcome.DONE;
            });
    // A consumer calls this when the signature or the rules digest of a message is not its own:
    // the other language's publisher is built from the same contract, so there are none.
    Events.ConsumerOptions consumer =
        new Events.ConsumerOptions().onContractMismatch(m -> mismatches.add(Json.object().put("what", text(m.toString())).build()));
    Transport.Subscription sub =
        channel.equals("a")
            ? ReceiverASubscriber.subscribe(broker.transport(), (ReceiverAEventHandlers) handler::handle, consumer)
            : ReceiverBSubscriber.subscribe(broker.transport(), (ReceiverBEventHandlers) handler::handle, consumer);
    say("READY", null);
    await(expected + " events and " + wantCopies + " dead letters", () -> handled.get() >= expected && copies.size() >= wantCopies);
    for (Json line : lines) {
      say("EVENT", line);
    }
    for (Json m : mismatches) {
      say("MISMATCH", m);
    }
    for (Json copy : copies) {
      say("DEAD", copy);
    }
    Map<String, Integer> parts = broker.partitions(topic, events.size() + 2);
    if (parts != null) {
      Json.Builder b = Json.object();
      parts.forEach((k, v) -> b.put(k, Json.of(v)));
      say("PARTITIONS", b.build());
    }
    sub.close();
    dead.close();
    say("DONE", null);
  }

  public static void main(String[] args) throws Exception {
    check(args.length == 4 && (args[2].equals("a") || args[2].equals("b")), "usage: Cross sender|receiver kafka|rabbitmq a|b events.json");
    List<InvoiceSettled> events = new ArrayList<>();
    Json.Obj firstWire = null;
    for (Json item : Json.parse(Files.readString(Path.of(args[3]), StandardCharsets.UTF_8)).asArray().items()) {
      events.add(InvoiceSettled.fromWire(item));
      if (firstWire == null) {
        firstWire = item.asObject();
      }
    }
    try (Broker broker = args[1].equals("kafka") ? kafka() : rabbitmq()) {
      if (args[0].equals("sender")) {
        sender(broker, args[2], events, firstWire);
      } else {
        receiver(broker, args[2], events);
      }
    }
  }
}
