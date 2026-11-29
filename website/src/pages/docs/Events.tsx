import { CodeBlock, Section, Sub, P, Info, Warn, List, Table } from './shared';

export default function Events() {
  return (
    <>
      <Section id="events" title="Events: channels, publishers and subscribers">
        <P>
          A service can <strong>publish</strong> events to a channel and <strong>subscribe</strong> to a channel.
          Events are declared like models and channels like services, and the same signatures, invariants and
          breaking-change checks apply. The contract does not name a broker: the adapter the service chose maps
          a channel to a Kafka topic or a RabbitMQ exchange. The reference is <code>spec/events.md</code>.
        </P>
        <Info>
          <strong>Status.</strong> This page describes the specification and what the generators emit. It does not say the
          feature is tested or ready for production: the test suites of these features had not been run when it was written.
        </Info>
        <CodeBlock title="events.veld" lang="veld">{`/// Published when a booking is paid.
event BookingPaid {
  bookingId: uuid
  amount: decimal
  paidAt: datetime
  rule positive: amount > 0
}

event BookingCancelled {
  bookingId: uuid
}

@topic("shop.bookings.v1")
channel BookingEvents {
  carries BookingPaid, BookingCancelled
  key bookingId
}

service Bookings at "/bookings" {
  publishes BookingEvents
}

service Notifications {
  subscribes BookingEvents as "notifications" {
    on BookingPaid -> sendReceipt
    on BookingCancelled -> sendApology
  }
}

example "a paid booking sends a receipt" {
  given event BookingPaid { amount: 120.00 }
  expect Notifications.sendReceipt called
}

example "an event that breaks its rule reaches no handler" {
  given event BookingPaid { amount: 0 }
  expect rejected
}`}</CodeBlock>
        <List>
          <li>
            <strong>An event</strong> is a record with the identity of an event: the fields of a model, its{' '}
            <code>rule</code> lines, no <code>extends</code>, no <code>@readonly</code> field. It may be named only in{' '}
            <code>carries</code>, <code>on</code>, <code>emits</code> and <code>given event</code>; as the type of a field or a
            response it is <code>E1001</code>.
          </li>
          <li>
            <strong>A channel</strong> <code>carries</code> one or more events. <code>@topic(&quot;name&quot;)</code> is the name
            producer and consumer agree on (default <code>&lt;package&gt;.&lt;Channel&gt;</code>). <code>key f</code> names a
            required field of every carried event that orders the stream; its type is <code>string</code>,{' '}
            <code>uuid</code>, <code>int</code> or <code>long</code>.
          </li>
          <li>
            <strong><code>publishes</code></strong> and <strong><code>subscribes C as &quot;group&quot;</code></strong> stand in a service. All
            running copies of a service share its group, so one copy handles each event. A service without
            endpoints needs no <code>at</code>, and has no HTTP surface. The graph of{' '}
            <code>publishes</code> and <code>subscribes</code> may contain cycles, like <code>consumes</code>.
          </li>
          <li>
            <code>veld check</code> reports a subscription to a channel that no service of the workspace publishes (
            <code>E1009</code>), a published channel nobody subscribes to (<code>W1001</code>) and an event of a published
            channel that no subscription handles (<code>W1002</code>).
          </li>
        </List>

        <Sub id="events-wire">What goes on the wire</Sub>
        <P>
          A message is a CloudEvents 1.0 event in the JSON structured format, written as RFC 8785 canonical JSON, so
          every target produces the same bytes for the same event, id and time. The <code>type</code> is the
          signature of the event, so identity survives every hop, and <code>veldrules</code> is its rules digest.
        </P>
        <CodeBlock title="One message (the real bytes have no spaces and no line breaks)" lang="text">{`{"data":{"amount":"120.00","bookingId":"5d2b3a0e-1c11-4a52-8d0f-0a4f1b7c9e21","paidAt":"2026-06-10T11:59:58Z"},
 "datacontenttype":"application/json","id":"0b5c9c3e-6a57-4d0e-9a55-1f0f6c2f7a11",
 "source":"veld:bookings/Bookings","specversion":"1.0","subject":"5d2b3a0e-1c11-4a52-8d0f-0a4f1b7c9e21",
 "time":"2026-06-10T12:00:00Z","type":"veld:bookings/BookingPaid@7ab31c90d2e4f611","veldrules":"3fa9c2e1b7d04a55"}`}</CodeBlock>

        <Sub id="events-promises">What Veld promises, and what it does not</Sub>
        <List>
          <li>
            <strong>An invalid event never leaves a generated publisher</strong> and never reaches a generated handler.
            That is a promise about the generated boundary: anything else that writes to the topic is outside it.
          </li>
          <li>
            <strong>Delivery is at least once.</strong> A handler may run more than once for one event. Write it to be
            idempotent, or give the consumer an inbox (below). Veld never promises exactly once.
          </li>
          <li>Order is promised per key, and only as far as the transport allows (the table below).</li>
          <li>
            <strong>Veld touches no database.</strong> The outbox and the inbox are interfaces you implement; Veld generates no
            tables, no SQL and no migrations.
          </li>
        </List>

        <Sub id="events-code">The generated publisher and subscriber</Sub>
        <P>
          The three server targets generate events (the clients generate nothing for them). A publisher has one
          method per carried event, and runs the shape check, the invariants, the key, the envelope and the bytes
          before it hands the message to a <strong>transport</strong>. A violation throws the typed{' '}
          <code>ValidationError</code> and <strong>nothing is sent</strong>.
        </P>
        <CodeBlock title="TypeScript (node server)" lang="ts">{`import { createBookingsPublisher, subscribeNotificationsEvents, veldEvents } from '@veld/api';

const transport = new veldEvents.MemoryTransport();

// The subscriber: one method per \`on\` line.
await subscribeNotificationsEvents(transport, {
  async sendReceipt(event, meta) { /* event: BookingPaid; meta: { id, source, type, subject, time, attempt } */ },
  async sendApology(event) { /* ... */ },
});

// The publisher: one member per channel, one method per carried event.
const bookings = createBookingsPublisher(transport);
await bookings.bookingEvents.bookingPaid({ bookingId, amount: '120.00', paidAt: new Date().toISOString() });

await transport.idle();   // a test can wait for every delivery without sleeping`}</CodeBlock>
        <P>
          Java and Rust use the same words in their casing. The consumer runs, in order: the envelope check, the
          event lookup (an event the subscription has no <code>on</code> line for is acknowledged and ignored, which is
          what makes adding an event to a channel safe for consumers generated earlier), the shape of the data, the
          invariants (only when the message&apos;s <code>veldrules</code> equals this consumer&apos;s own digest), the inbox, the
          handler, and the acknowledgement. A rejected message is reported to the hook{' '}
          <code>onEventRejected</code> and then acknowledged. The other hooks are <code>onContractMismatch</code>,{' '}
          <code>onRuleViolation</code> and <code>onHandlerError</code>.
        </P>
        <Info>
          Events share the rule machinery: a publisher computes <a href="#rules-derived">derived fields</a> before the
          invariants, and a subscriber computes them again from the data, never believing the value in the message.
          An audited rule (<code>@rollout(audit)</code>) never stops a publish or rejects a message.
        </Info>
      </Section>

      <Section id="events-transport" title="Transports: memory, Kafka and RabbitMQ">
        <P>
          Generated code depends only on a small <code>Transport</code> interface: <code>publish(topic, key, bytes)</code>{' '}
          and <code>subscribe(topic, group, deliver)</code>, where <code>deliver</code> answers <code>done</code> or{' '}
          <code>again</code>. Every server with events gets the <strong>memory transport</strong>, which has no dependency
          and lives in the process: it is for tests and for development, and it is what <code>veld test</code> uses. A
          message is delivered to one subscriber of each group that was subscribed when it was published, and a topic
          nobody subscribed to drops its messages.
        </P>
        <P>
          A broker adapter is a framework adapter: the one dependency generated code is allowed, using the standard
          client of the language. Choose it in <code>veld.toml</code>; without the option the server gets the memory
          transport only, and the generated bytes are what they were.
        </P>
        <CodeBlock title="services/notifications/veld.toml" lang="toml">{`[server]
emitter = "node"

[server.options]
messaging = ["kafka", "rabbitmq"]    # "kafka", "rabbitmq" or a list; an unknown value is E0802`}</CodeBlock>
        <Table
          head={['Target', 'Kafka client', 'RabbitMQ client']}
          rows={[
            [<code>node</code>, <code>kafkajs</code>, <code>amqplib</code>],
            [<>
              <code>java</code> (JDK and Spring)
            </>, <code>org.apache.kafka:kafka-clients</code>, <code>com.rabbitmq:amqp-client</code>],
            [<code>rust</code>, <code>rdkafka</code>, <code>lapin</code>],
          ]}
        />
        <P>
          <strong>You configure the connection.</strong> Addresses, TLS and credentials are in neither the contract nor{' '}
          <code>veld.toml</code>: the adapter is built from the client of the library that you configured (a{' '}
          <code>Kafka</code> instance in Node, a map of client properties in Java, a <code>ClientConfig</code> in Rust, an
          open AMQP connection for RabbitMQ in all three).
        </P>
        <CodeBlock title="TypeScript" lang="ts">{`import { Kafka } from 'kafkajs';

const kafka = new Kafka({ clientId: 'notifications', brokers: ['kafka:9092'] });
const transport = new KafkaTransport(kafka, { redelivery: { initialMs: 1000, maxMs: 30000 } });

const subscription = await subscribeNotificationsEvents(transport, handlers, { inbox });
// ...on shutdown
await subscription.close();
await transport.close();`}</CodeBlock>
        <P>
          Brokers do not share one semantics, so the portable contract is small, and a contract that asks for more
          than the chosen broker gives is refused with <code>E0801</code> at the line that asks. This is what each
          transport does:
        </P>
        <Table
          head={['', 'Memory', 'Kafka', 'RabbitMQ']}
          rows={[
            ['A topic is', 'a name in the process', 'a topic; the adapter does not create it', 'a durable fanout exchange, declared by the adapter'],
            ['A group is', 'subscribers that share the name', 'a consumer group', 'the consumers of the durable queue <topic>.<group>'],
            ['The key becomes', 'a field of the message', 'the record key; the partition is chosen as the Java client does, in every target', 'the routing key'],
            ['Order per key', 'publish order', 'within a partition', 'only while the queue has one active consumer'],
            ['publish completes', 'when queued', 'when all in-sync replicas have it', 'when the broker confirmed it'],
            ['Before a group first subscribed', 'dropped', 'read: a new group starts at the earliest offset', 'dropped: no queue was bound'],
          ]}
        />
        <Warn>
          A consumer-group assignment is not shared between Kafka clients of different languages, so the copies of one
          group must be copies of one generated service, in one target. Two targets on one topic is fine when each
          has its own group.
        </Warn>
      </Section>

      <Section id="events-delivery" title="Retry, dead letter and the inbox">
        <P>
          Three annotations on a channel say what happens when a handler fails. The consumer carries them out
          itself, so a channel behaves the same on every transport, the memory one included.
        </P>
        <CodeBlock title="events.veld" lang="veld">{`event BookingPaid {
  bookingId: uuid
}

@topic("shop.bookings.v1")
@retry(max: 5, backoff: exponential)
@deadLetter
@ordered
channel BookingEvents {
  carries BookingPaid
  key bookingId
}

service Bookings at "/bookings" {
  publishes BookingEvents
}

service Notifications {
  subscribes BookingEvents as "notifications" {
    on BookingPaid -> sendReceipt
  }
}`}</CodeBlock>
        <List>
          <li>
            <code>@retry(max: n, backoff: fixed | exponential)</code> (<code>max</code> from 0 to 100): when a handler fails,
            the consumer waits and runs it again, up to <code>n</code> more times. The waits are{' '}
            <code>retryDelayMs</code> (1000) for <code>fixed</code> and doubling for <code>exponential</code>, never more than{' '}
            <code>retryMaxDelayMs</code> (60000); a test passes a <code>sleep</code> that does not wait. Every failed run is
            reported to <code>onHandlerError</code> with <code>attempt</code> and <code>final</code>.
          </li>
          <li>
            <code>@deadLetter</code> gives the channel a topic <code>&lt;topic&gt;.dlq</code>. A rejected message, and a message
            whose retries are used up, is copied there, with the members <code>veldreason</code> (<code>malformed</code>,{' '}
            <code>shape</code>, <code>rule</code> or <code>handler</code>), <code>veldgroup</code> and <code>veldattempts</code> added.
            Nothing of a handler&apos;s error is copied: an error text may hold what must not be stored. Reading and
            replaying the dead-letter topic is the broker&apos;s job. The copy comes before the acknowledgement.
          </li>
          <li>
            <code>@ordered</code> asks for one total order across keys. A broker that can only give it by giving up
            parallel consumers does so (Kafka: every message to partition 0; RabbitMQ: a single-active-consumer
            queue); an adapter that cannot reports <code>E0801</code>.
          </li>
          <li>
            <code>W1003</code> says a channel has <code>@retry</code> and no <code>@deadLetter</code>: a message whose retries are
            used up is then gone, reported only to <code>onHandlerError</code>.
          </li>
        </List>

        <Sub id="events-inbox">The inbox</Sub>
        <P>
          Delivery is at least once on every broker, so a consumer accepts an optional <strong>inbox</strong>: an
          interface over your own store. <code>handle(source, id, run)</code> runs <code>run</code> and records the pair, or
          does nothing when the pair is already recorded, and answers whether it ran. When <code>run</code> fails the
          pair must not be recorded.
        </P>
        <CodeBlock title="TypeScript" lang="ts">{`const inbox: veldEvents.Inbox = {
  async handle(source, id, run) {
    return db.transaction(async (tx) => {
      if (!(await tx.insertIgnore('inbox', { source, id }))) return false;   // seen before
      await run();                                                          // the handler's own writes share tx
      return true;
    });
  },
};
await subscribeNotificationsEvents(transport, handlers, { inbox });`}</CodeBlock>
        <Warn>
          An inbox that records the pair in the <strong>same transaction</strong> as the handler&apos;s own writes prevents a
          duplicated business effect. One that cannot share a transaction narrows the window and does not close
          it. Veld generates the interface and a <code>MemoryInbox</code> for tests, nothing else.
        </Warn>
      </Section>

      <Section id="events-outbox" title="The outbox, emits, and AsyncAPI">
        <P>
          <code>publish</code> is not part of your database transaction. A state change that must not lose its event
          uses the <strong>outbox</strong>: the event is part of the move, and the handler writes it in the
          transaction that changes the state.
        </P>
        <CodeBlock title="bookings.veld" lang="veld">{`event BookingPaid {
  bookingId: uuid
  amount: decimal
}

@topic("shop.bookings.v1")
channel BookingEvents {
  carries BookingPaid
  key bookingId
}

enum BookingStatus {
  pending, paid, cancelled
  flow pending -> paid emits BookingPaid
  flow pending -> cancelled
  final paid, cancelled
}

model Booking {
  id: uuid @readonly
  status: BookingStatus = .pending
  amount: decimal
}

service Bookings at "/bookings" {
  publishes BookingEvents

  post "/{id}/pay" payBooking(id: uuid) -> 200 Booking {
    fact booking: Booking = id
    transition booking.status: pending -> paid
  }
}

example "a paid booking emits its event" {
  given booking = { status: .pending, amount: 120.00 }
  payBooking(id: booking.id) returns { status: .paid } -> ok
  expect emitted BookingPaid
}`}</CodeBlock>
        <List>
          <li>
            <code>flow pending -&gt; paid emits BookingPaid</code> says the event is part of that move. Every endpoint whose{' '}
            <code>transition</code> takes the edge belongs to a service that publishes a channel carrying the event (
            <code>E1011</code> otherwise).
          </li>
          <li>
            The hooks of the server require an <code>Outbox</code>: <code>save(topic, key, bytes)</code>, and for the relay{' '}
            <code>pending(limit)</code> and <code>done(entry)</code>. The handler of such an endpoint receives{' '}
            <code>emit</code> next to the facts and the transition, one function per event (<code>emit.bookingPaid(event)</code>
            ). It runs the publishing steps and then <code>outbox.save</code>; nothing goes to a transport.
          </li>
          <li>
            <strong>The server checks the handler.</strong> After a success the event must have been written exactly
            once. A success without it, or with it twice, or with another event than the edge emits, answers{' '}
            <code>500 Internal</code> and goes to <code>onError</code>: nobody should find out from a missing receipt that
            the state changed without its event.
          </li>
          <li>
            The <strong>relay</strong> (<code>runBookingsOutboxRelay(outbox, transport, options)</code>) takes up to{' '}
            <code>limit</code> pending entries (100), publishes each in the order <code>pending</code> gave them, calls{' '}
            <code>done</code> after the transport accepted it, and stops at the first failure so the order of a key is
            kept. Run it in a loop or from a job. A relay can publish an entry twice, which is why consumers need the
            inbox.
          </li>
        </List>
        <Warn>
          An outbox closes the gap between &quot;the state changed&quot; and &quot;the event was sent&quot; only when your
          implementation really shares the transaction of the state change. Veld cannot check that.
        </Warn>

        <Sub id="events-asyncapi">AsyncAPI</Sub>
        <P>
          <code>veld export asyncapi</code> writes an AsyncAPI 3.0 document as JSON: the channels with their topics and
          messages (the CloudEvents envelope with the event as its <code>data</code>), and one operation for each{' '}
          <code>publishes</code> and each subscription. It is deterministic, and the file is yours, like the OpenAPI file.
          Brokers are not written: they are the application&apos;s.
        </P>
        <CodeBlock title="Shell" lang="bash">{`veld export asyncapi -o asyncapi.json
veld export asyncapi --service Notifications`}</CodeBlock>
        <P>
          <code>veld diff</code> judges an event for both sides of the stream: consumers built from the old contract and
          consumers built from the new one that read old messages. An event added to a channel is compatible
          (consumers ignore what they have no <code>on</code> line for), an optional field added is compatible, a required
          field without a default added is breaking, a changed rule is possibly breaking, and an event removed from a
          channel, or a changed topic or key, is breaking. A flow that gains <code>emits</code> is compatible; one that loses it is
          possibly breaking.
        </P>
      </Section>
    </>
  );
}
