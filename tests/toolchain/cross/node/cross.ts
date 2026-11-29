// The Node half of the cross-language broker test (crates/emitters/java/tests/cross_brokers.rs).
//
//   node out/cross.js sender   <kafka|rabbitmq> <a|b> <events.json>
//   node out/cross.js receiver <kafka|rabbitmq> <a|b> <events.json>
//
// The sender publishes the events of the file through the generated `SenderPublisher` and a
// broker adapter, one line `SENT {..}` for each (what the publisher returned). The receiver
// subscribes with the generated `ReceiverSubscriber`, prints `READY`, then one line `EVENT {..}`
// for each event it decodes (the metadata and the canonical text of the decoded value), one line
// `MISMATCH {..}` for a message whose signature or rules digest is not the receiver's own,
// `DEAD {..}` for the copy on the dead-letter destination and, on Kafka, `PARTITIONS {..}`
// (the partition of every key, read back with a consumer of its own); then `DONE`.
// The topic names are in the generated code, which the test makes new for each run.
import * as fs from 'fs';

import * as amqp from 'amqplib';
import { Kafka, logLevel } from 'kafkajs';

import { InvoiceSettled } from './server/events/t';
import { KafkaTransport } from './server/server/kafka';
import { RabbitMqTransport } from './server/server/rabbitmq';
import { createSenderPublisher } from './server/server/sender-events';
import { subscribeReceiverAEvents } from './server/server/receiver-a-events';
import { subscribeReceiverBEvents } from './server/server/receiver-b-events';
import type { ConsumerOptions, EventMeta, Outcome, Transport } from './server/runtime/events';

const [role, brokerName, channel, eventsPath] = process.argv.slice(2);
if (role === undefined || brokerName === undefined || (channel !== 'a' && channel !== 'b') || eventsPath === undefined) {
  throw new Error('usage: cross.js sender|receiver kafka|rabbitmq a|b events.json');
}
const events = JSON.parse(fs.readFileSync(eventsPath, 'utf8')) as InvoiceSettled[];
const expected = events.filter((e) => e.memo !== 'boom').length;
const sleep = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms));
const say = (tag: string, value?: unknown): void => {
  console.log(value === undefined ? tag : `${tag} ${JSON.stringify(value)}`);
};

/** Waits until `done()` holds, for at most `ms`. */
async function until(what: string, done: () => boolean, ms = 60000): Promise<void> {
  const end = Date.now() + ms;
  while (!done()) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await sleep(25);
  }
}

const decoder = new TextDecoder();

interface Broker {
  transport: Transport;
  /** The topics of the generated channels (and their dead-letter topics) must exist before use. */
  prepare(topics: string[]): Promise<void>;
  /** The partition of every key of `topic`, or null where the broker has none. */
  partitions(topic: string, count: number): Promise<Record<string, number> | null>;
  close(): Promise<void>;
}

async function kafkaBroker(): Promise<Broker> {
  const bootstrap = (process.env['VELD_KAFKA'] ?? '').split(',').filter((b) => b !== '');
  if (bootstrap.length === 0) throw new Error('VELD_KAFKA names no broker');
  const kafka = new Kafka({ clientId: `veld-cross-node-${process.pid}`, brokers: bootstrap, logLevel: logLevel.NOTHING });
  const transport = new KafkaTransport(kafka, { redelivery: { initialMs: 50, maxMs: 400 } });
  return {
    transport,
    async prepare(topics) {
      const admin = kafka.admin();
      await admin.connect();
      // Six partitions: twelve keys must not all land in one. A topic that exists is left as it is.
      await admin.createTopics({ topics: topics.map((topic) => ({ topic, numPartitions: 6 })), waitForLeaders: true });
      await admin.disconnect();
    },
    async partitions(topic, count) {
      const seen: Record<string, number> = {};
      const consumer = kafka.consumer({ groupId: `veld-cross-raw-${process.pid}-${Date.now()}` });
      await consumer.connect();
      await consumer.subscribe({ topics: [topic], fromBeginning: true });
      await consumer.run({
        eachMessage: ({ partition, message }) => {
          seen[message.key === null ? '' : message.key.toString('utf8')] = partition;
          return Promise.resolve();
        },
      });
      await until(`${count} raw records of ${topic}`, () => Object.keys(seen).length >= count, 30000);
      await consumer.disconnect();
      return seen;
    },
    close: () => transport.close(),
  };
}

async function rabbitBroker(): Promise<Broker> {
  const url = process.env['VELD_RABBITMQ'];
  if (url === undefined || url === '') throw new Error('VELD_RABBITMQ holds no AMQP URL');
  const connection = await amqp.connect(url);
  const transport = new RabbitMqTransport(connection, { redelivery: { initialMs: 50, maxMs: 400 } });
  return {
    transport,
    prepare: () => Promise.resolve(),
    partitions: () => Promise.resolve(null),
    async close() {
      await transport.close();
      await connection.close();
    },
  };
}

async function sender(broker: Broker): Promise<void> {
  const publisher = createSenderPublisher(broker.transport);
  const channelOf = channel === 'a' ? publisher.crossA : publisher.crossB;
  for (const event of events) {
    say('SENT', await channelOf.invoiceSettled(event));
  }
}

async function receiver(broker: Broker): Promise<void> {
  const run = process.env['VELD_CROSS_RUN'] ?? '';
  const topic = `veld.cross.${run}.${channel}`;
  await broker.prepare([topic, `${topic}.dlq`]);
  let handled = 0;
  const handler = (event: InvoiceSettled, meta: EventMeta): void => {
    if (event.memo === 'boom') throw new Error('the handler refuses this one');
    handled += 1;
    say('EVENT', { meta, canonical: InvoiceSettled.canonical(event) });
  };
  const copies: Record<string, unknown>[] = [];
  const dead = await broker.transport.subscribe(`${topic}.dlq`, `cross-dlq-reader-${run}-${channel}`, (m) => {
    copies.push({ key: m.key, ...(JSON.parse(decoder.decode(m.bytes)) as Record<string, unknown>) });
    return Promise.resolve<Outcome>('done');
  });
  const subscribe = channel === 'a' ? subscribeReceiverAEvents : subscribeReceiverBEvents;
  // A consumer calls this when the signature or the rules digest of a message is not its own:
  // the other language's publisher must be built from the same contract, so there are none.
  const options: ConsumerOptions = { onContractMismatch: (m) => say('MISMATCH', m) };
  const sub = await subscribe(broker.transport, { settled: handler }, options);
  say('READY');
  const wantCopies = events.length - expected;
  await until(`${expected} events and ${wantCopies} dead letters`, () => handled >= expected && copies.length >= wantCopies);
  for (const copy of copies) say('DEAD', copy);
  const parts = await broker.partitions(topic, events.length);
  if (parts !== null) say('PARTITIONS', parts);
  await sub.close();
  await dead.close();
  say('DONE');
}

async function main(): Promise<void> {
  const broker = brokerName === 'kafka' ? await kafkaBroker() : await rabbitBroker();
  try {
    if (role === 'sender') await sender(broker);
    else await receiver(broker);
  } finally {
    await broker.close();
  }
}

main().then(
  () => process.exit(0),
  (e: unknown) => {
    console.error(e);
    process.exit(1);
  },
);
