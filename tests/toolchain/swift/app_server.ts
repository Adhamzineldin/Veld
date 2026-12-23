// The generated Node server of tests/toolchain/swift/app.veld for the Swift client. Prints
// `PORT=<n>` and serves until stdin closes. Some paths under `/raw` answer what no generated server
// would, for the errors of the transport.
import http from 'node:http';
import type { AddressInfo } from 'node:net';
import { WebSocketServer } from 'ws';
import * as srv from './server/index';

const GUEST: srv.User = { id: '11111111-1111-4111-8111-111111111111', roles: ['staff'], suspended: false };
const store = new Map<string, srv.Booking>();
let nextId = 1;
const sleep = (ms: number): Promise<void> => new Promise((r) => setTimeout(r, ms));

const find = (id: string): srv.Booking => {
  const booking = store.get(id);
  if (!booking) throw new srv.NotFound({ resource: 'booking' });
  return booking;
};

const impl: srv.DeskService = {
  async book(req) {
    if (req.body.guest === 'taken') throw new srv.RoomTaken({ room: 'r1', until: '2026-01-02T00:00:00.5+01:00' });
    if (req.body.guest === 'closed') throw new srv.Closed({ reason: 'holiday' }, { status: 503 });
    const id = `00000000-0000-4000-8000-${String(nextId++).padStart(12, '0')}`;
    const booking = { ...req.body, id, nights: req.body.guests * 2 } as srv.Booking;
    store.set(id, booking);
    return booking;
  },
  async getBooking(req) {
    return find(req.id);
  },
  async rename(req) {
    const old = find(req.id);
    const booking = { ...old, guest: req.body.guest, revision: String(BigInt(old.revision) + 1n) };
    store.set(req.id, booking);
    return booking;
  },
  async refund(req) {
    return find(req.id);
  },
  async slow() {
    await sleep(1500);
  },
  async limited() {
    return 'limited';
  },
  async counted() {
    return 'counted';
  },
  async whoBasic(_req, ctx) {
    return JSON.stringify(ctx.principal);
  },
  async whoKey(_req, ctx) {
    return JSON.stringify(ctx.principal);
  },
  async kinds(req) {
    return req as unknown as srv.veld.Json;
  },
  async blob() {
    return Buffer.from([0, 1, 254, 255]).toString('base64');
  },
  async nothing() {},
};

/** The clock of the limits stands still until a client asks for `/raw/tick`. */
let now = 1_000_000;

const hooks = {
  limiter: new srv.veld.MemoryLimiter({ now: () => now }),
  auth: {
    bearer: async (token: string) => (token === 'good' ? GUEST : null),
    basic: async (user: string, password: string) =>
      password === 'pä:ss' ? { ...GUEST, roles: [user] } : null,
    apiKey: async (key: string) => (key === 'k1' ? { ...GUEST, roles: ['key'] } : null),
  },
  flags: new srv.veld.MemoryFlagProvider(),
  address: () => 'local',
  caller: (user: { id: string }) => user.id,
  idempotency: { store: new srv.veld.MemoryIdempotencyStore(), caller: (user: { id: string }) => user.id },
  facts: { booking: async (id: string) => store.get(id) ?? null },
} as unknown as srv.DeskHooks;

const handler = srv.toNodeHttp(srv.createDeskHandler(impl, hooks));

/** What the client saw on the wire, and answers a generated server never gives. */
function raw(path: string, req: http.IncomingMessage, res: http.ServerResponse): void {
  const json = { 'content-type': 'application/json' };
  if (path.startsWith('/raw/tick')) {
    now += 1000;
    res.writeHead(204).end();
  } else if (path.startsWith('/raw/html')) res.writeHead(502, { 'content-type': 'text/html' }).end('<h1>Bad gateway</h1>');
  else if (path.startsWith('/raw/text')) res.writeHead(200, json).end('{"cut":');
  else if (path.startsWith('/raw/empty')) res.writeHead(200, json).end();
  else if (path.startsWith('/raw/shape')) res.writeHead(200, json).end('{"id":"secret-value"}');
  else if (path.startsWith('/raw/drop')) req.socket.destroy();
  else if (path.startsWith('/raw/cut')) {
    res.writeHead(200, { ...json, 'content-length': '100' });
    res.write('{');
    setTimeout(() => req.socket.destroy(), 50);
  } else res.writeHead(404).end();
}

const server = http.createServer((req, res) => {
  const path = req.url ?? '';
  if (path.startsWith('/raw/')) raw(path, req, res);
  else handler(req, res);
});
/** Three long messages and the end of the socket, all at once. */
const sockets = new WebSocketServer({ noServer: true });
server.on('upgrade', (req, socket, head) => {
  sockets.handleUpgrade(req, socket, head, (ws) => {
    for (const letter of ['a', 'b', 'c']) ws.send(JSON.stringify({ data: letter.repeat(100_000) }));
    ws.close(1000);
  });
});
server.listen(0, '127.0.0.1', () => {
  process.stdout.write(`PORT=${String((server.address() as AddressInfo).port)}\n`);
});
process.stdin.on('end', () => process.exit(0));
process.stdin.resume();
