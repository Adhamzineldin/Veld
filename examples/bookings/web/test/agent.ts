// An AI agent on the bookings API: it knows only the tools of src/mcp.ts, which it starts over stdin
// and stdout the way an agent host does. It books a room for Ann, and is stopped by the same rules,
// with the same errors, as the web app.
// Usage: VELD_BOOKINGS_URL=http://127.0.0.1:3000 npm test
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { BookingsClient, veld } from '@veld/web';

type Json = Record<string, any>;

const DOUBLE = '00000000-0000-4000-8000-0000000000a1';
const CLOSED = '00000000-0000-4000-8000-0000000000a3';
const stay = { start: '2031-06-10T00:00:00Z', end: '2031-06-12T00:00:00Z' };

const baseUrl: string = process.env.VELD_BOOKINGS_URL ?? '';
assert.ok(baseUrl, 'set VELD_BOOKINGS_URL to the running server');

/** The tools of one user: a process of their own, which holds their token. */
class Agent {
  private readonly child;
  private readonly waiting = new Map<number, (reply: Json) => void>();
  private next = 0;

  constructor(token?: string) {
    const env: NodeJS.ProcessEnv = { ...process.env, VELD_BOOKINGS_URL: baseUrl };
    delete env.VELD_BOOKINGS_TOKEN;
    if (token) env.VELD_BOOKINGS_TOKEN = token;
    const main = fileURLToPath(new URL('../src/mcp.ts', import.meta.url));
    this.child = spawn(process.execPath, ['--import', 'tsx', main], { env, stdio: ['pipe', 'pipe', 'inherit'] });
    createInterface({ input: this.child.stdout }).on('line', (line) => {
      const reply = JSON.parse(line) as Json;
      this.waiting.get(reply.id)?.(reply);
    });
  }

  request(method: string, params: Json = {}): Promise<Json> {
    const id = ++this.next;
    this.child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method, params })}\n`);
    return new Promise((resolve, reject) => {
      this.waiting.set(id, resolve);
      this.child.once('exit', () => reject(new Error('the MCP server ended')));
    });
  }

  /** Calls a tool that must work. */
  async use(name: string, args: Json = {}): Promise<any> {
    const { result } = await this.request('tools/call', { name, arguments: args });
    assert.equal(result.isError, false, JSON.stringify(result));
    return JSON.parse(result.content[0].text);
  }

  /** Calls a tool that must be refused. */
  async refused(name: string, args: Json = {}): Promise<Json> {
    const { result } = await this.request('tools/call', { name, arguments: args });
    assert.equal(result.isError, true, JSON.stringify(result));
    return result.structuredContent;
  }

  /** The end of its input ends the server. */
  close(): Promise<void> {
    return new Promise((resolve) => {
      this.child.once('exit', () => resolve());
      this.child.stdin.end();
    });
  }
}

/** What the same call answers the web app. */
async function inTheApp(token: string, call: (c: BookingsClient) => Promise<unknown>): Promise<Json> {
  try {
    await call(new BookingsClient({ baseUrl, auth: { bearer: () => token } }));
  } catch (e) {
    assert.ok(veld.isVeldError(e), String(e));
    return { error: e.title, status: e.status, data: JSON.parse(veld.canonicalError(e)) };
  }
  throw new Error('the call was expected to fail');
}

async function main(): Promise<void> {
  const ann = new Agent('token-ann');
  const others = { bob: new Agent('token-bob'), eve: new Agent('token-eve'), nobody: new Agent() };

  const hello = await ann.request('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'agent', version: '1' } });
  assert.equal(hello.result.serverInfo.name, 'bookings');
  const tools = (await ann.request('tools/list')).result.tools as Json[];
  const create = tools.find((t) => t.name === 'Bookings_createBooking')!;
  assert.match(create.description, /RoomFull/, 'the agent reads the rules before it calls');
  assert.equal(create.annotations.destructiveHint, true);

  // It books a room and pays, acting as Ann.
  const rooms: Json[] = await ann.use('Bookings_listRooms');
  const room = rooms.find((r) => !r.closed && r.capacity >= 2)!;
  const booking = await ann.use('Bookings_createBooking', { body: { roomId: room.id, guests: 2, ...stay } });
  assert.equal(booking.status, 'pending');
  assert.equal(booking.guestId, (await ann.use('Bookings_whoAmI')).id);
  assert.equal((await ann.use('Bookings_payBooking', { id: booking.id, body: { amount: booking.total } })).status, 'paid');

  // The same refusals as in the web app: from the client's own check, from a `require`, from the
  // state machine and from the policies.
  const same = async (agent: Agent, token: string, name: string, args: Json, call: (c: BookingsClient) => Promise<unknown>, error: string): Promise<Json> => {
    const { violations, ...refusal } = await agent.refused(name, args);
    assert.equal(refusal.error, error, JSON.stringify(refusal));
    assert.deepEqual(refusal, await inTheApp(token, call));
    return { ...refusal, violations };
  };
  const book = (agent: Agent, token: string, body: { roomId: string; guests: number; start: string; end: string }, error: string): Promise<Json> =>
    same(agent, token, 'Bookings_createBooking', { body }, (c) => c.createBooking({ body }), error);
  const backwards = await book(ann, 'token-ann', { roomId: DOUBLE, guests: 2, start: stay.end, end: stay.start }, 'ValidationError');
  assert.equal(backwards.violations[0].message, 'The stay must end after it starts');
  const full = await book(ann, 'token-ann', { roomId: DOUBLE, guests: 3, ...stay }, 'RoomFull');
  assert.equal(full.data.capacity, 2);
  await book(ann, 'token-ann', { roomId: CLOSED, guests: 1, ...stay }, 'RoomClosed');
  const suspended = await book(others.eve, 'token-eve', { roomId: DOUBLE, guests: 1, ...stay }, 'Forbidden');
  assert.equal(suspended.data.message, 'A suspended account cannot book');
  const { id } = booking;
  await same(ann, 'token-ann', 'Bookings_payBooking', { id, body: { amount: booking.total } }, (c) => c.payBooking({ id, body: { amount: booking.total } }), 'InvalidTransition');
  await same(others.bob, 'token-bob', 'Bookings_getBooking', { id }, (c) => c.getBooking({ id }), 'Forbidden');
  assert.equal((await others.nobody.refused('Bookings_listBookings')).error, 'Unauthorized');

  await Promise.all([ann, ...Object.values(others)].map((a) => a.close()));
  console.log('agent ok');
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
