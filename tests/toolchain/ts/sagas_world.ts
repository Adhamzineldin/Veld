// The world a generated orchestrator is run in for the script cases of the sagas
// (tests/rules/sagas/orchestrator.json, and the saga examples as the reference runs them): a clock
// that moves only when the orchestrator waits or a scripted answer takes time, a `sleep` that does
// not wait, fake clients that answer by the script, and a store that can kill the "process" after
// the n-th save or the n-th call. A kill is a process that never continues: the save or the call
// never returns and its timers are gone; the "restart" is a second store object over the same data
// and a call of `resume<Service>Sagas`.
//
// Expects `./server` generated from a contract with the services `Rooms`, `Payments`, `Bookings`
// and the service `Checkout` with the sagas `checkout`, `review`, `quick` and `split` of
// tests/rules/sagas/checkout.veld (`HoldRequest` and `ChargeRequest` renamed).
import * as srv from './server/index';

export interface Answer {
  kind: 'ok' | 'error' | 'none';
  value?: unknown;
  decl?: string;
  data?: unknown;
  status?: number;
  after_ms?: number;
}

export interface Stop {
  after_save?: number;
  after_call?: number;
  down_ms?: number;
}

export interface Existing {
  fingerprint: string;
  status: srv.veldSagas.SagaStatus;
  answer?: srv.veldSagas.SagaAnswer | null;
}

export interface Script {
  steps?: Record<string, Answer[]>;
  undos?: Record<string, Answer[]>;
  stops?: Stop[];
  existing?: Existing;
}

export interface Expect {
  status: srv.veldSagas.SagaStatus;
  answer?: srv.veldSagas.SagaAnswer;
  calls: Record<string, unknown>[];
  compensated?: string[];
  stuck_hook?: boolean;
  save_statuses?: string[];
  step_statuses?: Record<string, string>;
  restarts?: number;
  replayed?: boolean;
}

export interface SagaCase {
  name: string;
  endpoint: string;
  id: string;
  scope?: string | null;
  start_ms?: number;
  fingerprint?: string;
  params: Record<string, unknown>;
  script: Script;
  expect: Expect;
}

export interface CallRecord {
  n: number;
  phase: 'step' | 'learn' | 'undo';
  step: string;
  service: string;
  endpoint: string;
  key: string;
  attempt: number;
  args: Record<string, unknown>;
  at_ms: number;
}

const NEVER = (): Promise<never> => new Promise<never>(() => undefined);

function pascal(name: string): string {
  return name.charAt(0).toUpperCase() + name.slice(1);
}

/** Every one of the services' clients is a proxy: `clients.rooms.hold(req, init)` is a call of the world. */
function proxyClients(world: World): srv.CheckoutSagaClients {
  const out: Record<string, unknown> = {};
  for (const key of ['bookings', 'payments', 'rooms']) {
    out[key] = new Proxy(
      {},
      {
        get: (_target, method) => (req: Record<string, unknown>) => world.call(key, String(method), req),
      },
    );
  }
  return out as unknown as srv.CheckoutSagaClients;
}

/** The store of one "process": the data is the world's, the identity is this object's. */
class View implements srv.veldSagas.SagaStore {
  constructor(private readonly world: World) {}

  async create(state: srv.veldSagas.SagaState): Promise<'created' | 'exists'> {
    const made = await this.world.mem.create(state);
    if (made === 'created') await this.world.saved(state);
    return made;
  }

  async save(state: srv.veldSagas.SagaState): Promise<void> {
    await this.world.mem.save(state);
    await this.world.saved(state);
  }

  load(id: string): Promise<srv.veldSagas.SagaState | null> {
    return this.world.mem.load(id);
  }

  unfinished(limit: number): Promise<srv.veldSagas.SagaState[]> {
    return this.world.mem.unfinished(limit);
  }

  claim(id: string, owner: string, untilMs: number): Promise<boolean> {
    return Promise.resolve(this.world.claim(id, owner, untilMs));
  }
}

export class World {
  now: number;
  readonly startMs: number;
  readonly calls: CallRecord[] = [];
  readonly saveStatuses: string[] = [];
  readonly compensated: string[] = [];
  readonly stuck: srv.veldSagas.SagaState[] = [];
  restarts = 0;
  saves = 0;
  /** The most the call that is being made may take: the end of its window, as the orchestrator says. */
  limitMs = Number.POSITIVE_INFINITY;
  /** The last state that was saved. */
  last: srv.veldSagas.SagaState | null = null;
  readonly mem: srv.veldSagas.MemorySagaStore;
  readonly options: srv.veldSagas.SagaOptions;
  readonly clients: srv.CheckoutSagaClients;
  private readonly attempts = new Map<string, number>();
  /** The claims of the process that is alive: a process that dies takes its claims with it (they lapse), so a restart forgets them without moving the clock. */
  private readonly claims = new Map<string, { owner: string; until: number }>();
  private readonly stopsSave: Stop[];
  private readonly stopsCall: Stop[];
  private readonly steps: string[];
  private view: View;
  private down = 0;
  private fire: () => void = () => undefined;
  crashed: Promise<void>;

  constructor(readonly c: SagaCase) {
    this.startMs = c.start_ms ?? 0;
    this.now = this.startMs;
    this.mem = new srv.veldSagas.MemorySagaStore({ clock: () => this.now });
    this.stopsSave = (c.script.stops ?? []).filter((s) => s.after_save !== undefined).map((s) => ({ ...s }));
    this.stopsCall = (c.script.stops ?? []).filter((s) => s.after_call !== undefined).map((s) => ({ ...s }));
    const name = c.endpoint.split('.')[1] ?? '';
    const plan = Object.values(srv.checkoutSagaPlans).find((p) => p.operation.includes(`.${name}@`));
    this.steps = (plan?.steps ?? []).map((s) => s.name);
    this.options = {
      clock: () => this.now,
      sleep: (ms) => {
        this.now += ms;
        return Promise.resolve();
      },
      limit: (ms, call) => {
        this.limitMs = ms;
        return call(undefined);
      },
      leaseMs: 1000,
    };
    this.clients = proxyClients(this);
    this.view = new View(this);
    this.crashed = new Promise<void>((resolve) => {
      this.fire = resolve;
    });
  }

  hooks(view: View = this.view): srv.CheckoutHooks {
    const sagas = {
      store: view,
      clients: this.clients,
      onSagaStuck: (state: srv.veldSagas.SagaState): void => {
        this.stuck.push(state);
      },
      options: this.options,
    };
    return { sagas } as unknown as srv.CheckoutHooks;
  }

  /** `claim` of the store: one orchestrator holds a saga until its lease ends, the same orchestrator renews it. */
  claim(id: string, owner: string, untilMs: number): boolean {
    const held = this.claims.get(id);
    if (held !== undefined && held.owner !== owner && held.until > this.now) return false;
    this.claims.set(id, { owner, until: untilMs });
    return true;
  }

  /** The process dies: whoever called goes on never. */
  private crash(downMs: number): Promise<never> {
    this.down = downMs;
    this.fire();
    return NEVER();
  }

  /** The process is started again: the clock moves on, and a new store object over the same data answers. */
  restart(): void {
    this.now += this.down;
    this.restarts += 1;
    this.claims.clear();
    this.view = new View(this);
    this.crashed = new Promise<void>((resolve) => {
      this.fire = resolve;
    });
  }

  currentHooks(): srv.CheckoutHooks {
    return this.hooks(this.view);
  }

  /** A save was made: counted, remembered, and maybe the last one the process makes. */
  async saved(state: srv.veldSagas.SagaState): Promise<void> {
    this.saves += 1;
    this.saveStatuses.push(state.status);
    this.last = JSON.parse(JSON.stringify(state)) as srv.veldSagas.SagaState;
    const stop = this.stopsSave.find((s) => s.after_save === this.saves);
    if (stop !== undefined) {
      this.stopsSave.splice(this.stopsSave.indexOf(stop), 1);
      await this.crash(stop.down_ms ?? 0);
    }
  }

  private parse(key: string): { step: string; undo: boolean } {
    const id = this.c.id;
    for (const step of this.steps) {
      if (key === `${id}.${step}`) return { step, undo: false };
      if (key === `${id}.${step}.undo`) return { step, undo: true };
    }
    throw new Error(`a call with the key ${key}, which is no step of ${this.c.endpoint}`);
  }

  /** One call of a step or of an undo: its effect is the record, its answer the script's. */
  async call(service: string, method: string, req: Record<string, unknown>): Promise<unknown> {
    const key = String(req['idempotencyKey']);
    const { step, undo } = this.parse(key);
    const attempt = (this.attempts.get(key) ?? 0) + 1;
    this.attempts.set(key, attempt);
    const learning = !undo && this.last?.steps.find((s) => s.name === step)?.status === 'unknown';
    const args = { ...req };
    delete args['idempotencyKey'];
    this.calls.push({
      n: this.calls.length + 1,
      phase: undo ? 'undo' : learning ? 'learn' : 'step',
      step,
      service: pascal(service),
      endpoint: method,
      key,
      attempt,
      args,
      at_ms: this.now - this.startMs,
    });
    const stop = this.stopsCall.find((s) => s.after_call === this.calls.length);
    if (stop !== undefined) {
      this.stopsCall.splice(this.stopsCall.indexOf(stop), 1);
      return this.crash(stop.down_ms ?? 0);
    }
    const list = (undo ? this.c.script.undos : this.c.script.steps)?.[step] ?? [];
    const answer: Answer = list.length === 0 ? { kind: 'ok' } : (list[Math.min(attempt - 1, list.length - 1)] as Answer);
    const after = answer.after_ms ?? 0;
    if (after > this.limitMs) {
      this.now += this.limitMs;
      throw new srv.veldSagas.SagaTimeout();
    }
    this.now += after;
    switch (answer.kind) {
      case 'ok':
        if (undo) this.compensated.push(step);
        return answer.value;
      case 'none':
        throw new srv.veld.VeldTransportError('no answer');
      case 'error': {
        const Class = (srv as unknown as Record<string, unknown>)[answer.decl ?? ''] as
          | (new (data: unknown, init: { status?: number }) => Error)
          | undefined;
        if (Class === undefined) throw new Error(`the script answers ${answer.decl ?? ''}, which is no error of the contract`);
        const status = answer.status ?? (Class as unknown as { defaultStatus?: number }).defaultStatus;
        throw new Class(answer.data ?? {}, status === undefined ? {} : { status });
      }
    }
  }
}

export interface Outcome {
  world: World;
  response: srv.veld.VeldResponse | null;
  state: srv.veldSagas.SagaState | null;
}

/** The answer of a response as the reference writes it: the status, the name of the error and the body. */
export function answerOf(res: srv.veld.VeldResponse): srv.veldSagas.SagaAnswer {
  if (res.headers['content-type'] === 'application/problem+json') {
    const problem = JSON.parse(res.body ?? 'null') as { title: string; data: unknown };
    return { status: res.status, error: problem.title, body: problem.data };
  }
  return { status: res.status, error: null, body: res.body === null ? null : (JSON.parse(res.body) as unknown) };
}

const RUNTIME = { services: { bookings: { url: 'http://bookings.test' }, payments: { url: 'http://payments.test' }, rooms: { url: 'http://rooms.test' } } };

/** The fingerprint the runtime computes for the parameters of an endpoint. */
export function fingerprintOf(endpoint: string, params: Record<string, unknown>): string {
  const ep = srv.checkoutEndpoints({} as srv.CheckoutService).find((e) => e.name === endpoint);
  if (ep === undefined) throw new Error(`no endpoint ${endpoint}`);
  return srv.veld.sagaSupport.fingerprint(ep, params);
}

/** Runs one case through the generated handler, with the stops and restarts its script asks for. */
export async function runCase(c: SagaCase): Promise<Outcome> {
  const world = new World(c);
  const [service, name] = c.endpoint.split('.');
  assert(service === 'Checkout' && name !== undefined, `the case ${c.name} is for ${c.endpoint}`);
  const ep = srv.checkoutEndpoints({} as srv.CheckoutService).find((e) => e.name === name);
  if (ep === undefined) throw new Error(`no endpoint ${name}`);
  const params = c.params;
  if (c.script.existing !== undefined) {
    const e = c.script.existing;
    await world.mem.create({
      id: c.id,
      operation: ep.sig,
      scope: c.scope ?? null,
      fingerprint: e.fingerprint === '$same' ? fingerprintOf(name, params) : e.fingerprint,
      status: e.status,
      parameters: {},
      deadline: 0,
      steps: [],
      failedStep: null,
      answer: e.answer ?? null,
    });
  }
  const handler = srv.createCheckoutHandler({} as srv.CheckoutService, world.hooks(), RUNTIME as never);
  const request = { method: 'POST', path: ep.path, headers: { 'idempotency-key': c.id }, body: params['body'] };
  let pending: Promise<srv.veld.VeldResponse | null> = handler(request);
  let response: srv.veld.VeldResponse | null = null;
  for (;;) {
    const first = await Promise.race([
      pending.then((res) => ({ done: true as const, res })),
      world.crashed.then(() => ({ done: false as const })),
    ]);
    if (first.done) {
      response = first.res;
      break;
    }
    world.restart();
    pending = srv.resumeCheckoutSagas(world.currentHooks(), world.options).then(() => null);
  }
  return { world, response, state: await world.mem.load(c.id) };
}

function assert(ok: boolean, message: string): asserts ok {
  if (!ok) throw new Error(message);
}

function same(a: unknown, b: unknown): boolean {
  return JSON.stringify(sorted(a)) === JSON.stringify(sorted(b));
}

function sorted(v: unknown): unknown {
  if (Array.isArray(v)) return v.map(sorted);
  if (typeof v === 'object' && v !== null) {
    return Object.fromEntries(
      Object.entries(v as Record<string, unknown>)
        .sort(([x], [y]) => (x < y ? -1 : x > y ? 1 : 0))
        .map(([k, x]) => [k, sorted(x)]),
    );
  }
  return v;
}

/** What differs between a run and what its case expects: the calls with their keys, arguments and virtual times, the saves, the final state and the answer. */
export function differences(c: SagaCase, out: Outcome): string[] {
  const want = c.expect;
  const problems: string[] = [];
  const check = (what: string, ok: boolean, expected: unknown, actual: unknown): void => {
    if (!ok) problems.push(`${what}: expected ${JSON.stringify(expected)}, found ${JSON.stringify(actual)}`);
  };
  const { world, state } = out;
  const existing = c.script.existing !== undefined;
  check('status', state?.status === want.status, want.status, state?.status);
  if (want.answer !== undefined) {
    // A request that went through is answered by its response; one that was stopped and resumed, by the saved answer.
    const reply = existing || (world.restarts === 0 && out.response !== null) ? (out.response === null ? null : answerOf(out.response)) : state?.answer;
    check('answer', same(reply, want.answer), want.answer, reply);
    if (!existing) check('saved answer', same(state?.answer, want.answer), want.answer, state?.answer);
  }
  check('compensated', same(world.compensated, want.compensated ?? []), want.compensated ?? [], world.compensated);
  check('stuck_hook', (world.stuck.length > 0) === (want.stuck_hook ?? false), want.stuck_hook ?? false, world.stuck.length > 0);
  check('restarts', world.restarts === (want.restarts ?? 0), want.restarts ?? 0, world.restarts);
  const replayed = out.response?.headers['veld-idempotent-replay'] === 'true';
  check('replayed', replayed === (want.replayed ?? false), want.replayed ?? false, replayed);
  if (want.save_statuses !== undefined) check('saves', same(world.saveStatuses, want.save_statuses), want.save_statuses, world.saveStatuses);
  if (want.step_statuses !== undefined) {
    const actual = Object.fromEntries((state?.steps ?? []).map((s) => [s.name, s.status]));
    check('steps', same(actual, want.step_statuses), want.step_statuses, actual);
  }
  if (want.calls.length !== world.calls.length) {
    check('calls', false, `${want.calls.length} calls`, world.calls.map((k) => `${k.step} ${k.key}`));
    return problems;
  }
  want.calls.forEach((expected, i) => {
    const actual = world.calls[i] as unknown as Record<string, unknown>;
    for (const [member, value] of Object.entries(expected)) {
      check(`call ${i + 1} \`${member}\``, same(actual[member], value), value, actual[member]);
    }
  });
  return problems;
}
