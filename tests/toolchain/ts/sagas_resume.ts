// The gate of spec/platform.md section 21, with the memory store and real HTTP between the
// services: the orchestrator is stopped after every save and resumed, for a saga that completes and
// for sagas that fail at each step, and every run ends `completed` or `compensated` with each
// call's effect present once or undone once. Two resumers on one store do not double an effect.
// A stop is a process that never continues: the save never returns, the request never answers; the
// "restart" is a second store object over the same data (another process) and `resumeShopSagas`.
// Expects `./server` (Shop), `./steps` (Rooms, Payments).
import assert from 'node:assert/strict';
import * as shop from './server/index';
import { Ledger, RUNTIME, book, orchestratorClients, serveSteps, shopHooks } from './sagas_steps';

const ORDER = { roomId: 'r-1', amount: 100 };

/** The data of the store is shared; each "process" has a view of its own that can be told to die after its n-th save. */
class Process implements shop.veldSagas.SagaStore {
  saves = 0;
  died: Promise<void>;
  private fire: () => void = () => undefined;

  constructor(
    private readonly data: shop.veldSagas.MemorySagaStore,
    private readonly dieAfter: number,
  ) {
    this.died = new Promise<void>((resolve) => {
      this.fire = resolve;
    });
  }

  private async counted(): Promise<void> {
    this.saves += 1;
    if (this.saves === this.dieAfter) {
      this.fire();
      await new Promise<never>(() => undefined);
    }
  }

  async create(state: shop.veldSagas.SagaState): Promise<'created' | 'exists'> {
    const made = await this.data.create(state);
    if (made === 'created') await this.counted();
    return made;
  }

  async save(state: shop.veldSagas.SagaState): Promise<void> {
    await this.data.save(state);
    await this.counted();
  }

  load(id: string): Promise<shop.veldSagas.SagaState | null> {
    return this.data.load(id);
  }

  unfinished(limit: number): Promise<shop.veldSagas.SagaState[]> {
    return this.data.unfinished(limit);
  }

  claim(id: string, owner: string, untilMs: number): Promise<boolean> {
    return this.data.claim(id, owner, untilMs);
  }
}

type Failure = 'none' | 'hold' | 'charge' | 'confirm';

function configure(ledger: Ledger, failure: Failure): void {
  ledger.failHold = failure === 'hold';
  ledger.failCharge = failure === 'charge';
  ledger.failConfirm = failure === 'confirm';
}

function hooksOf(store: shop.veldSagas.SagaStore, url: string, stuck: shop.veldSagas.SagaState[]): shop.ShopHooks {
  return shopHooks({
    store,
    clients: orchestratorClients(url),
    onSagaStuck: (s) => {
      stuck.push(s);
    },
    options: { owner: `process-${Math.random()}` },
  });
}

/** One run: stopped after the `n`-th save (`0`: never), then resumed. Answers whether the run reached the stop. */
async function run(failure: Failure, n: number): Promise<boolean> {
  const ledger = new Ledger();
  configure(ledger, failure);
  const steps = await serveSteps(ledger);
  try {
    const data = new shop.veldSagas.MemorySagaStore();
    const first = new Process(data, n);
    const stuck: shop.veldSagas.SagaState[] = [];
    const handler = shop.createShopHandler({}, hooksOf(first, steps.url, stuck), RUNTIME as never);
    const request = book(handler, 'alice', 'k-1', ORDER);
    const outcome = await Promise.race([request.then(() => 'answered' as const), first.died.then(() => 'died' as const)]);
    const id = shop.veldSagas.sagaId('alice', 'k-1');
    if (outcome === 'died') {
      // Another process takes over the saga that was left.
      // After the last save there is nothing to take over: the state is already `completed` or `compensated`.
      const left = await data.load(id);
      const unfinished = left !== null && (left.status === 'running' || left.status === 'compensating');
      const second = new Process(data, 0);
      const report = await shop.resumeShopSagas(hooksOf(second, steps.url, stuck));
      assert.deepEqual(report.resumed, unfinished ? [id] : [], `stop after save ${n} (${failure})`);
    }
    const state = await data.load(id);
    const where = `stop after save ${n} (${failure})`;
    assert.ok(state !== null, where);
    assert.ok(state.status === 'completed' || state.status === 'compensated', `${where}: ${state.status}`);
    assert.equal(stuck.length, 0, where);
    // Each effect is present once, or undone once: the balance is zero when it failed, one of each when it did not.
    const done = failure === 'none';
    assert.deepEqual(ledger.open, done ? { rooms: 1, charged: 1 } : { rooms: 0, charged: 0 }, where);
    assert.ok(ledger.holds.length <= 1 && ledger.charges.length <= 1 && ledger.releases.length <= 1 && ledger.refunds.length <= 1, where);
    assert.equal(ledger.confirms.length, failure === 'none' ? 1 : 0, where);
    assert.equal(state.status, done ? 'completed' : 'compensated', where);
    return outcome === 'died';
  } finally {
    await steps.close();
  }
}

async function everyStop(): Promise<void> {
  for (const failure of ['none', 'hold', 'charge', 'confirm'] as const) {
    let stops = 0;
    for (let n = 1; ; n++) {
      if (!(await run(failure, n))) break;
      stops += 1;
    }
    assert.ok(stops >= 2, `${failure}: the run saves more than once`);
  }
}

/** Two processes resume one saga that was left: one of them takes it, the effects are not doubled. */
async function twoResumers(): Promise<void> {
  const ledger = new Ledger();
  const steps = await serveSteps(ledger);
  try {
    const data = new shop.veldSagas.MemorySagaStore();
    const stuck: shop.veldSagas.SagaState[] = [];
    // The process dies after the save that follows the first step.
    const first = new Process(data, 2);
    const handler = shop.createShopHandler({}, hooksOf(first, steps.url, stuck), RUNTIME as never);
    void book(handler, 'alice', 'k-1', ORDER);
    await first.died;
    const reports = await Promise.all(
      [new Process(data, 0), new Process(data, 0)].map((p) => shop.resumeShopSagas(hooksOf(p, steps.url, stuck))),
    );
    const resumed = reports.map((r) => r.resumed.length).sort();
    assert.deepEqual(resumed, [0, 1], 'one resumer takes the saga, the other leaves it alone');
    assert.deepEqual(ledger.open, { rooms: 1, charged: 1 });
    assert.deepEqual([ledger.holds.length, ledger.charges.length, ledger.confirms.length], [1, 1, 1]);
    const state = await data.load(shop.veldSagas.sagaId('alice', 'k-1'));
    assert.equal(state?.status, 'completed');
  } finally {
    await steps.close();
  }
}

async function main(): Promise<void> {
  await everyStop();
  await twoResumers();
  console.log('sagas_resume: ok');
}

main().catch((e: unknown) => {
  console.error(e);
  process.exit(1);
});
