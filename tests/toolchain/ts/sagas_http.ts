// A saga over real requests (spec/platform.md sections 17 and 18): the generated `Shop` server and
// its orchestrator with the memory store, and the generated `Rooms` and `Payments` served for real
// (`sagas_steps.ts`); the orchestrator calls them through the generated clients over HTTP.
// Covered: a saga that completes; one that fails at each step and is compensated in reverse order;
// a compensation that is refused ends `stuck` and calls the hook; the same key again replays,
// `SagaFailed` included; another body with the key is `409`; a saga that still runs is `409`; the
// keys of two callers do not meet; a missing key is `422`; the step services see the keys of 18.1
// and the credentials of the orchestrator, never the caller's; the generated client calls the saga
// like any `post`. Expects `./server` (Shop), `./steps` (Rooms, Payments) and `./client`.
import assert from 'node:assert/strict';
import http from 'node:http';
import type { AddressInfo } from 'node:net';
import * as cli from './client/index';
import * as shop from './server/index';
import { Ledger, RUNTIME, book, orchestratorClients, serveSteps, shopHooks } from './sagas_steps';

const ORDER = { roomId: 'r-1', amount: 100 };
const OTHER = 'this idempotency key was used with other parameters';
const RUNNING = 'a request with this idempotency key is still running';

interface Rig {
  ledger: Ledger;
  store: shop.veldSagas.MemorySagaStore;
  stuck: shop.veldSagas.SagaState[];
  handler: shop.veld.VeldHandler;
  close(): Promise<void>;
}

async function rig(): Promise<Rig> {
  const ledger = new Ledger();
  const steps = await serveSteps(ledger);
  const store = new shop.veldSagas.MemorySagaStore();
  const stuck: shop.veldSagas.SagaState[] = [];
  const sagas: shop.ShopSagaHooks = {
    store,
    clients: orchestratorClients(steps.url),
    onSagaStuck: (state) => {
      stuck.push(state);
    },
  };
  const handler = shop.createShopHandler({}, shopHooks(sagas), RUNTIME as never);
  return { ledger, store, stuck, handler, close: steps.close };
}

function json(res: shop.veld.VeldResponse | null): { status: number; type?: string; data: unknown; replay: boolean } {
  assert.ok(res !== null);
  const body = res.body === null ? null : (JSON.parse(res.body) as Record<string, unknown>);
  const problem = res.headers['content-type'] === 'application/problem+json';
  return {
    status: res.status,
    ...(problem && body !== null ? { type: String(body['title']) } : {}),
    data: problem && body !== null ? body['data'] : body,
    replay: res.headers['veld-idempotent-replay'] === 'true',
  };
}

function ids(state: shop.veldSagas.SagaState | null): string {
  assert.ok(state !== null);
  return state.id;
}

async function completes(): Promise<void> {
  const r = await rig();
  try {
    const out = json(await book(r.handler, 'alice', 'k-1', ORDER));
    assert.equal(out.status, 201);
    assert.deepEqual(out.data, { id: 'b-1' });
    assert.deepEqual([r.ledger.holds.length, r.ledger.charges.length, r.ledger.confirms.length], [1, 1, 1]);
    // The id of the saga is the key in the scope of the caller: 16 hex characters of the digest, a dot, the key.
    const [first] = await r.store.unfinished(10);
    assert.equal(first, undefined);
    const state = await r.store.load(shop.veldSagas.sagaId('alice', 'k-1'));
    assert.equal(state?.status, 'completed');
    assert.equal(state?.scope, 'alice');
    assert.match(ids(state), /^[0-9a-f]{16}\.k-1$/);
    // The step services saw the keys of section 18.1 and the credentials of the orchestrator.
    const id = ids(state);
    assert.deepEqual(
      r.ledger.seen.map((s) => [s.op, s.key]),
      [
        ['hold', `${id}.hold`],
        ['charge', `${id}.charge`],
        ['confirm', `${id}.confirm`],
      ],
    );
    assert.ok(r.ledger.seen.every((s) => s.authorization === 'Bearer orchestrator'), 'never the caller\'s credentials');
  } finally {
    await r.close();
  }
}

async function failsAtEachStep(): Promise<void> {
  // The first step is refused with an error the saga declares: it is answered as it was, nothing is undone.
  let r = await rig();
  try {
    r.ledger.failHold = true;
    const out = json(await book(r.handler, 'alice', 'k-1', ORDER));
    assert.deepEqual([out.status, out.type, out.data], [409, 'RoomFull', { capacity: 0 }]);
    assert.deepEqual(r.ledger.seen.map((s) => s.op), ['hold']);
  } finally {
    await r.close();
  }
  // The second: the room is released, and the answer is the declared error of the step.
  r = await rig();
  try {
    r.ledger.failCharge = true;
    const out = json(await book(r.handler, 'alice', 'k-1', ORDER));
    assert.deepEqual([out.status, out.type, out.data], [402, 'PaymentDeclined', { reason: 'funds' }]);
    assert.deepEqual(r.ledger.seen.map((s) => s.op), ['hold', 'charge', 'release']);
    assert.deepEqual(r.ledger.open, { rooms: 0, charged: 0 });
    assert.ok(r.ledger.seen[2]?.key.endsWith('.hold.undo'));
  } finally {
    await r.close();
  }
  // The last: an error the saga does not declare is `502 SagaFailed`, and both steps are undone in reverse order.
  r = await rig();
  try {
    r.ledger.failConfirm = true;
    const out = json(await book(r.handler, 'alice', 'k-1', ORDER));
    assert.deepEqual([out.status, out.type, out.data], [502, 'SagaFailed', { step: 'confirm', compensated: true }]);
    assert.deepEqual(r.ledger.seen.map((s) => s.op), ['hold', 'charge', 'confirm', 'refund', 'release']);
    assert.deepEqual(r.ledger.open, { rooms: 0, charged: 0 });
  } finally {
    await r.close();
  }
}

async function stuckCompensation(): Promise<void> {
  const r = await rig();
  try {
    r.ledger.failConfirm = true;
    r.ledger.failRefund = true;
    const out = json(await book(r.handler, 'alice', 'k-1', ORDER));
    assert.deepEqual([out.status, out.type, out.data], [502, 'SagaFailed', { step: 'confirm', compensated: false }]);
    assert.equal(r.stuck.length, 1, 'onSagaStuck is called once');
    assert.equal(r.stuck[0]?.status, 'stuck');
    const state = await r.store.load(shop.veldSagas.sagaId('alice', 'k-1'));
    assert.equal(state?.status, 'stuck', 'the state stays in the store');
    // The room is not released: the saga stops where the compensation failed.
    assert.deepEqual(r.ledger.open, { rooms: 1, charged: 1 });
    // Again: the saved answer, `SagaFailed` included, with the replay header.
    const again = json(await book(r.handler, 'alice', 'k-1', ORDER));
    assert.deepEqual([again.status, again.type, again.data, again.replay], [502, 'SagaFailed', { step: 'confirm', compensated: false }, true]);
    assert.equal(r.stuck.length, 1);
  } finally {
    await r.close();
  }
}

async function keys(): Promise<void> {
  const r = await rig();
  try {
    const first = json(await book(r.handler, 'alice', 'k-1', ORDER));
    assert.equal(first.replay, false);
    const calls = r.ledger.seen.length;
    // The same key and body: the answer again, no call.
    const again = json(await book(r.handler, 'alice', 'k-1', ORDER));
    assert.deepEqual([again.status, again.data, again.replay], [201, first.data, true]);
    assert.equal(r.ledger.seen.length, calls);
    // The same key and another body: `409 Conflict` with the message of 11.10.
    const other = json(await book(r.handler, 'alice', 'k-1', { roomId: 'r-2', amount: 100 }));
    assert.deepEqual([other.status, other.type, other.data], [409, 'Conflict', { message: OTHER }]);
    // Another caller with the same key starts a saga of its own.
    const bob = json(await book(r.handler, 'bob', 'k-1', ORDER));
    assert.equal(bob.status, 201);
    assert.equal(bob.replay, false);
    assert.equal(r.ledger.seen.length, calls * 2);
    // No key, no saga: `422`, and the store is not touched.
    const none = json(await book(r.handler, 'alice', undefined, ORDER));
    assert.equal(none.status, 422);
    // No credentials: `401`.
    const anonymous = await r.handler({ method: 'POST', path: '/shop/book', headers: { 'idempotency-key': 'k-9' }, body: ORDER });
    assert.equal(anonymous?.status, 401);
    assert.equal(await r.store.load('k-9'), null);
  } finally {
    await r.close();
  }
}

async function stillRunning(): Promise<void> {
  const r = await rig();
  try {
    let open: () => void = () => undefined;
    r.ledger.gate = new Promise<void>((resolve) => {
      open = resolve;
    });
    const entered = new Promise<void>((resolve) => {
      r.ledger.entered = resolve;
    });
    const running = book(r.handler, 'alice', 'k-1', ORDER);
    await entered;
    const conflict = json(await book(r.handler, 'alice', 'k-1', ORDER));
    assert.deepEqual([conflict.status, conflict.type, conflict.data], [409, 'Conflict', { message: RUNNING }]);
    open();
    assert.equal(json(await running).status, 201);
  } finally {
    await r.close();
  }
}

async function throughTheClient(): Promise<void> {
  const r = await rig();
  const server = http.createServer(shop.toNodeHttp(r.handler));
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    const url = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    const client = new cli.ShopClient({ baseUrl: url, headers: { authorization: 'Bearer alice' } });
    // To a client the saga is an ordinary `post` with a required key.
    const booked = await client.book({ body: ORDER, idempotencyKey: 'k-client' });
    assert.deepEqual(booked, { id: 'b-1' });
    assert.deepEqual(await client.book({ body: ORDER, idempotencyKey: 'k-client' }), { id: 'b-1' });
    assert.equal(r.ledger.holds.length, 1);
    r.ledger.failCharge = true;
    await assert.rejects(client.book({ body: ORDER, idempotencyKey: 'k-declined' }), (e: unknown) => cli.PaymentDeclined.matches(e));
  } finally {
    server.closeAllConnections();
    server.close();
    await r.close();
  }
}

async function main(): Promise<void> {
  await completes();
  await failsAtEachStep();
  await stuckCompensation();
  await keys();
  await stillRunning();
  await throughTheClient();
  console.log('sagas_http: ok');
}

main().catch((e: unknown) => {
  console.error(e);
  process.exit(1);
});
