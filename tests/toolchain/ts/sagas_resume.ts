// The gate of spec/platform.md section 21, with the memory store and real HTTP between the
// services: the orchestrator is stopped after every save and resumed, for a saga that completes and
// for sagas that fail at each step, and every run ends `completed` or `compensated` with each
// call's effect present once or undone once. Two resumers on one store do not double an effect.
// Every orchestrator holds a claim while it runs (spec/platform.md 18.1 item 13): a resumer leaves a
// saga that a live orchestrator runs, one that holds an old listing leaves a saga that has ended, and
// an orchestrator whose renewal is refused stops at once and saves nothing more. A process that dies
// takes its claims with it: its lease lapses, which `Process` models by giving them up when it dies.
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
  /** How many times a claim was asked for, and how many of them were granted. */
  claims = 0;
  granted = 0;
  /** From this claim on (1 is the first) the store refuses every claim: `0` never. */
  refuseFrom = 0;
  died: Promise<void>;
  private fire: () => void = () => undefined;
  private readonly held = new Map<string, string>();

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
      // The process dies, and its leases lapse.
      for (const [id, owner] of this.held) await this.data.claim(id, owner, 0);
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

  async claim(id: string, owner: string, untilMs: number): Promise<boolean> {
    this.claims += 1;
    if (this.refuseFrom > 0 && this.claims >= this.refuseFrom) return false;
    const ok = await this.data.claim(id, owner, untilMs);
    if (ok) {
      this.granted += 1;
      this.held.set(id, owner);
    }
    return ok;
  }
}

/** A process whose listing of unfinished sagas is an old one. */
class StaleListing extends Process {
  constructor(
    data: shop.veldSagas.MemorySagaStore,
    private readonly listing: shop.veldSagas.SagaState[],
  ) {
    super(data, 0);
  }

  override unfinished(): Promise<shop.veldSagas.SagaState[]> {
    return Promise.resolve(this.listing);
  }
}

type Failure = 'none' | 'hold' | 'charge' | 'confirm';

function configure(ledger: Ledger, failure: Failure): void {
  ledger.failHold = failure === 'hold';
  ledger.failCharge = failure === 'charge';
  ledger.failConfirm = failure === 'confirm';
}

function hooksOf(
  store: shop.veldSagas.SagaStore,
  url: string,
  stuck: shop.veldSagas.SagaState[],
  owner = `process-${Math.random()}`,
): shop.ShopHooks {
  return shopHooks({
    store,
    clients: orchestratorClients(url),
    onSagaStuck: (s) => {
      stuck.push(s);
    },
    options: { owner },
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


/** A resumer that holds an old listing, after the orchestrator that ran the saga has finished it: it does nothing. */
async function staleListing(): Promise<void> {
  const ledger = new Ledger();
  const steps = await serveSteps(ledger);
  try {
    const data = new shop.veldSagas.MemorySagaStore();
    const stuck: shop.veldSagas.SagaState[] = [];
    const first = new Process(data, 2);
    const handler = shop.createShopHandler({}, hooksOf(first, steps.url, stuck), RUNTIME as never);
    void book(handler, 'alice', 'k-1', ORDER);
    await first.died;
    const id = shop.veldSagas.sagaId('alice', 'k-1');
    const listing = await data.unfinished(100);
    assert.deepEqual(listing.map((l) => l.id), [id], 'the saga was left running');
    // Another process finishes it. Its lease ends afterwards (the time passes), so the old listing can claim it.
    const finisher = await shop.resumeShopSagas(hooksOf(new Process(data, 0), steps.url, stuck, 'finisher'));
    assert.deepEqual(finisher.resumed, [id]);
    await data.claim(id, 'finisher', 0);
    const before = JSON.stringify(await data.load(id));
    const effects = [ledger.holds.length, ledger.charges.length, ledger.confirms.length, ledger.seen.length];
    const late = new StaleListing(data, listing);
    const report = await shop.resumeShopSagas(hooksOf(late, steps.url, stuck));
    assert.deepEqual(report.resumed, [], 'a saga that has ended is left alone');
    assert.equal(report.skipped, 1);
    assert.equal(late.granted, 1, 'the claim was granted: it is the reload that left the saga alone');
    assert.equal(late.saves, 0, 'nothing was saved');
    assert.equal(JSON.stringify(await data.load(id)), before);
    assert.deepEqual([ledger.holds.length, ledger.charges.length, ledger.confirms.length, ledger.seen.length], effects, 'no call was made');
  } finally {
    await steps.close();
  }
}

/** A resumer meets a saga that a live orchestrator is running (it is in the middle of a call): it leaves it alone. */
async function liveOrchestrator(): Promise<void> {
  const ledger = new Ledger();
  const steps = await serveSteps(ledger);
  try {
    const data = new shop.veldSagas.MemorySagaStore();
    const stuck: shop.veldSagas.SagaState[] = [];
    let release: () => void = () => undefined;
    ledger.gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const inside = new Promise<void>((resolve) => {
      ledger.entered = resolve;
    });
    const handler = shop.createShopHandler({}, hooksOf(new Process(data, 0), steps.url, stuck), RUNTIME as never);
    const request = book(handler, 'alice', 'k-1', ORDER);
    await inside;
    const id = shop.veldSagas.sagaId('alice', 'k-1');
    // The saga is `running` in the store and a resumer in another process sees it, but the starter holds the claim.
    const other = new Process(data, 0);
    const report = await shop.resumeShopSagas(hooksOf(other, steps.url, stuck));
    assert.deepEqual(report.resumed, [], 'one saga is run by one orchestrator at a time');
    assert.equal(report.skipped, 1);
    assert.equal(other.granted, 0);
    release();
    const response = await request;
    assert.equal(response?.status, 201);
    assert.equal((await data.load(id))?.status, 'completed');
    assert.deepEqual([ledger.holds.length, ledger.charges.length, ledger.confirms.length], [1, 1, 1]);
  } finally {
    await steps.close();
  }
}

/** An orchestrator whose renewal is refused stops at once: no call, nothing more saved, and the request is told the saga is running. */
async function refusedRenewal(): Promise<void> {
  const ledger = new Ledger();
  const steps = await serveSteps(ledger);
  try {
    const data = new shop.veldSagas.MemorySagaStore();
    const stuck: shop.veldSagas.SagaState[] = [];
    // The first claim (right after `create`) is granted; the renewal before the first call is refused.
    const only = new Process(data, 0);
    only.refuseFrom = 2;
    const handler = shop.createShopHandler({}, hooksOf(only, steps.url, stuck), RUNTIME as never);
    const response = await book(handler, 'alice', 'k-1', ORDER);
    assert.equal(response?.status, 409, 'another orchestrator has the saga: the key is still running');
    assert.equal(only.saves, 1, 'only the save that created the saga');
    assert.equal(ledger.seen.length, 0, 'no call was made');
    const state = await data.load(shop.veldSagas.sagaId('alice', 'k-1'));
    assert.equal(state?.status, 'running');
    assert.deepEqual(state?.steps.map((x) => x.status), ['pending', 'pending', 'pending']);
  } finally {
    await steps.close();
  }
}

async function main(): Promise<void> {
  await everyStop();
  await twoResumers();
  await staleListing();
  await liveOrchestrator();
  await refusedRenewal();
  console.log('sagas_resume: ok');
}

main().catch((e: unknown) => {
  console.error(e);
  process.exit(1);
});
