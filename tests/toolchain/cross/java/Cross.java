package veldtest;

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
import org.apache.kafka.common.TopicPartition;
import org.apache.kafka.common.errors.TopicExistsException;
import org.apache.kafka.common.serialization.ByteArrayDeserializer;
import org.apache.kafka.common.serialization.StringDeserializer;

/**
 * The Java half of the cross-language broker test (crates/emitters/java/tests/cross_brokers.rs).
 *
 * <pre>
 * java veldtest.Cross sender   kafka|rabbitmq a|b events.json
 * java veldtest.Cross receiver kafka|rabbitmq a|b events.json
 * </pre>
 *
 * The sender publishes the events of the file through the generated {@code SenderPublisher} and a
 * broker adapter, one line {@code SENT {..}} for each (what the publisher returned). The receiver
 * subscribes with the generated {@code ReceiverSubscriber}, prints {@code READY}, then one line
 * {@code EVENT {..}} for each event it decodes (the metadata and the canonical text of the decoded
 * value), one line {@code MISMATCH {..}} for a message whose signature or rules digest is not its
 * own, one line {@code DEAD {..}} for the copy on the dead-letter destination and, on Kafka,
 * {@code PARTITIONS {..}} (the partition of every key, read back with a consumer of its own); then
 * {@code DONE}. The environment has {@code VELD_CROSS_RUN}, the name the test put into the topics.
 */
public final class Cross {
  private Cross() {}

  private static String bootstrap;

  /** The broker adapter and what the roles need besides {@link Transport}. */
  private interface Broker extends AutoCloseable {
    Transport transport();

    void prepare(List<String> topics) throws Exception;

    /** The partition of every key of the topic, or null where the broker has none. */
    Map<String, Integer> partitions(String topic, int count) throws Exception;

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
      public void close() throws java.io.IOException {
        transport.close();
        connection.close();
      }
    };
  }

  // -- the roles ------------------------------------------------------------------------------

  private static void sender(Broker broker, String channel, List<InvoiceSettled> events) {
    SenderPublisher publisher = SenderPublisher.create(broker.transport());
    for (InvoiceSettled event : events) {
      Events.PublishedEvent sent =
          channel.equals("a") ? publisher.crossA().invoiceSettled(event) : publisher.crossB().invoiceSettled(event);
      say("SENT", metaJson(sent.id(), sent.source(), sent.type(), sent.subject(), sent.time()));
    }
  }

  private static void receiver(Broker broker, String channel, List<InvoiceSettled> events) throws Exception {
    String run = System.getenv("VELD_CROSS_RUN");
    check(run != null && !run.isEmpty(), "VELD_CROSS_RUN is not set");
    String topic = "veld.cross." + run + "." + channel;
    broker.prepare(List.of(topic, topic + ".dlq"));
    int expected = (int) events.stream().filter(e -> !"boom".equals(e.memo())).count();
    int wantCopies = events.size() - expected;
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
              Json.Obj copy = Json.parse(new String(m.bytes(), StandardCharsets.UTF_8)).asObject();
              copies.add(m.key() == null ? copy : copy.with("key", text(m.key())));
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
    Map<String, Integer> parts = broker.partitions(topic, events.size());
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
    for (Json item : Json.parse(Files.readString(Path.of(args[3]), StandardCharsets.UTF_8)).asArray().items()) {
      events.add(InvoiceSettled.fromWire(item));
    }
    try (Broker broker = args[1].equals("kafka") ? kafka() : rabbitmq()) {
      if (args[0].equals("sender")) {
        sender(broker, args[2], events);
      } else {
        receiver(broker, args[2], events);
      }
    }
  }
}
