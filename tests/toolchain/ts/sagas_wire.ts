// The state of a saga keeps the value of a step in wire form (spec/platform.md 18.1 item 13), so a
// store shared by processes of different targets reads it the same way, and the orchestrator decodes
// it when a later call reads it. Expects `./server` generated from
// tests/toolchain/contract/sagas/wire.veld with the target option `sagas = "experimental"`; the
// clients are fakes that answer in the source form of the application.
import assert from 'node:assert/strict';
import * as srv from './server/index';

const RUNTIME = { services: { bookings: { url: 'http://clock.test' } } };
const STAMP = { id: 's-1', takenAt: '2026-11-29T10:00:00.250Z', seq: '9007199254740993' };

interface Fake {
  readonly clients: unknown;
  readonly used: Record<string, unknown>[];
}

function fakeClients(): Fake {
  const used: Record<string, unknown>[] = [];
  const clock = {
    stamp: (): Promise<unknown> => Promise.resolve(STAMP),
    redeem: (req: Record<string, unknown>): Promise<unknown> => {
      used.push(req);
      return Promise.resolve({ id: 'r-1' });
    },
    drop: (): Promise<undefined> => Promise.resolve(undefined),
  };
  return { clients: { clock }, used };
}

function hooksOf(store: srv.veldSagas.SagaStore, fake: Fake): srv.WireHooks {
  return { sagas: { store, clients: fake.clients } } as unknown as srv.WireHooks;
}

/** The saga runs: what it stored for the first step has the wire names, and the second call read the source names. */
async function storedInWireForm(): Promise<void> {
  const store = new srv.veldSagas.MemorySagaStore();
  const fake = fakeClients();
  const handler = srv.createWireHandler({} as srv.WireService, hooksOf(store, fake), RUNTIME as never);
  const res = await handler({ method: 'POST', path: '/wire/go', headers: { 'idempotency-key': 'k-1' }, body: { ref: 'x' } });
  assert.equal(res?.status, 201);
  const state = await store.load('k-1');
  assert.equal(state?.status, 'completed');
  const stored = state?.steps[0]?.value as Record<string, unknown>;
  assert.deepEqual(Object.keys(stored).sort(), ['id', 'seq_no', 'taken_at'], 'the state keeps the wire names');
  assert.equal(stored['taken_at'], STAMP.takenAt);
  // The call of the second step (redeem) read `stamp.takenAt` of the decoded value.
  assert.deepEqual(fake.used.map((u) => (u as { body: unknown }).body), [{ id: 's-1', takenAt: STAMP.takenAt }]);
  // The answer is the wire value of the last step.
  assert.deepEqual(JSON.parse(res?.body ?? 'null'), { id: 'r-1' });
}

/** A saga left by another process, whose first step is stored in wire form, goes on and reads it as the application does. */
async function readFromAWireState(): Promise<void> {
  const store = new srv.veldSagas.MemorySagaStore();
  const fake = fakeClients();
  const operation = Object.keys(srv.wireSagaPlans)[0] as string;
  await store.create({
    id: 'k-2',
    operation,
    scope: null,
    fingerprint: 'f',
    status: 'running',
    parameters: { body: { ref: 'x' } },
    deadline: Date.now() + 60000,
    steps: [
      { name: 'stamp', status: 'done', value: { id: 's-2', taken_at: '2026-11-29T11:00:00Z', seq_no: '7' } },
      { name: 'redeem', status: 'pending' },
    ],
    failedStep: null,
    answer: null,
  });
  const report = await srv.resumeWireSagas(hooksOf(store, fake));
  assert.deepEqual(report.resumed, ['k-2']);
  assert.deepEqual(fake.used.map((u) => (u as { body: unknown }).body), [{ id: 's-2', takenAt: '2026-11-29T11:00:00Z' }]);
  assert.equal((await store.load('k-2'))?.status, 'completed');
}

async function main(): Promise<void> {
  await storedInWireForm();
  await readFromAWireState();
  console.log('sagas_wire: ok');
}

main().catch((e: unknown) => {
  console.error(e);
  process.exit(1);
});
