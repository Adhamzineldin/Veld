// The two services a saga calls, served for real (spec/platform.md section 18): `Rooms` and
// `Payments` of tests/toolchain/contract/sagas/shop.veld from the generated server in `./steps`,
// over HTTP on one port, with a ledger of what they did. Each effect is counted once per
// idempotency key, because the generated handler of an `@idempotent` endpoint answers a key it has
// seen from its store; a test reads the ledger to see that an effect is present once or undone once.
// The `Shop` server and its orchestrator are in `./server`.
import http from 'node:http';
import type { AddressInfo } from 'node:net';
import * as steps from './steps/index';
import * as shop from './server/index';

export interface Seen {
  op: string;
  key: string;
  authorization: string | undefined;
}

/** What the step services did, and what they are told to refuse. */
export class Ledger {
  readonly seen: Seen[] = [];
  /** Effects: the keys under which each took place. */
  readonly holds: string[] = [];
  readonly releases: string[] = [];
  readonly charges: string[] = [];
  readonly refunds: string[] = [];
  readonly confirms: string[] = [];
  failHold = false;
  failCharge = false;
  failConfirm = false;
  failRefund = false;
  /** Held until released: a call that must still be running when another request arrives. */
  gate: Promise<void> | null = null;
  entered: () => void = () => undefined;

  /** The balance of rooms held and not released, and of charges not refunded. */
  get open(): { rooms: number; charged: number } {
    return { rooms: this.holds.length - this.releases.length, charged: this.charges.length - this.refunds.length };
  }
}

function header(ctx: steps.veld.RequestContext, name: string): string {
  const v = ctx.headers[name];
  return (Array.isArray(v) ? v[0] : v) ?? '';
}

export function serviceImpls(ledger: Ledger): { rooms: steps.RoomsService; payments: steps.PaymentsService } {
  const note = (op: string, ctx: steps.veld.RequestContext): string => {
    const key = header(ctx, 'idempotency-key');
    ledger.seen.push({ op, key, authorization: ctx.headers['authorization'] as string | undefined });
    return key;
  };
  const rooms: steps.RoomsService = {
    async hold(_req, ctx) {
      const key = note('hold', ctx);
      ledger.entered();
      if (ledger.gate !== null) await ledger.gate;
      if (ledger.failHold) throw new steps.RoomFull({ capacity: 0 });
      ledger.holds.push(key);
      return { id: `h-${ledger.holds.length}`, bookingId: `b-${ledger.holds.length}` };
    },
    async release(_req, ctx) {
      ledger.releases.push(note('release', ctx));
    },
  };
  const payments: steps.PaymentsService = {
    async charge(_req, ctx) {
      const key = note('charge', ctx);
      if (ledger.failCharge) throw new steps.PaymentDeclined({ reason: 'funds' });
      ledger.charges.push(key);
      return { id: `c-${ledger.charges.length}` };
    },
    async refund(_req, ctx) {
      const key = note('refund', ctx);
      if (ledger.failRefund) throw new steps.NotFound({});
      ledger.refunds.push(key);
    },
    async confirm(req, ctx) {
      const key = note('confirm', ctx);
      if (ledger.failConfirm) throw new steps.NotFound({});
      ledger.confirms.push(key);
      return { id: req.id };
    },
  };
  return { rooms, payments };
}

export interface Running {
  url: string;
  close(): Promise<void>;
}

/** Serves both step services on one port. The handlers are the production ones, with a memory store for their keys. */
export async function serveSteps(ledger: Ledger): Promise<Running> {
  const impls = serviceImpls(ledger);
  const hooks = { idempotency: { store: new steps.veld.MemoryIdempotencyStore() } };
  const runtime = {};
  const rooms = steps.createRoomsHandler(impls.rooms, hooks, runtime as never);
  const payments = steps.createPaymentsHandler(impls.payments, hooks, runtime as never);
  const both = Object.assign(async (req: steps.veld.VeldRequest) => (await rooms(req)) ?? payments(req), { ws: rooms.ws });
  const server = http.createServer(steps.toNodeHttp(both));
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const port = (server.address() as AddressInfo).port;
  return {
    url: `http://127.0.0.1:${port}`,
    close: () =>
      new Promise<void>((resolve) => {
        server.closeAllConnections();
        server.close(() => resolve());
      }),
  };
}

/** What the orchestrator is given: the clients of the step services, with its own credentials. */
export function orchestratorClients(url: string): shop.ShopSagaClients {
  const runtime = { services: { payments: { url }, rooms: { url } } };
  return shop.createClients(runtime as never, { headers: { authorization: 'Bearer orchestrator' } }) as unknown as shop.ShopSagaClients;
}

/** The hooks of the `Shop` handler: the callers are `alice` and `bob`, whose token is their name. */
export function shopHooks(sagas: shop.ShopSagaHooks): shop.ShopHooks {
  return {
    auth: { bearer: async (token: string) => token },
    idempotency: { caller: (principal: unknown) => String(principal) },
    sagas,
  } as unknown as shop.ShopHooks;
}

export const RUNTIME = { services: { payments: { url: 'http://127.0.0.1:1' }, rooms: { url: 'http://127.0.0.1:1' } } };

/** `POST /shop/book` through the handler, as `token`, with the key. */
export function book(
  handler: shop.veld.VeldHandler,
  token: string,
  key: string | undefined,
  body: { roomId: string; amount: number },
): Promise<shop.veld.VeldResponse | null> {
  const headers: Record<string, string> = { authorization: `Bearer ${token}` };
  if (key !== undefined) headers['idempotency-key'] = key;
  return handler({ method: 'POST', path: '/shop/book', headers, body });
}
