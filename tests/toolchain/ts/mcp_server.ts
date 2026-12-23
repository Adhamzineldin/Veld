// The generated MCP server (`mcp = true`) driven like an agent drives it: JSON-RPC lines in, lines
// out. The clients are the generated ones over a fetch that records each request.
import assert from 'node:assert/strict';
import { PassThrough } from 'node:stream';
import { ShopClient, Taken, mcpServer, mcpTools, serveMcp } from './client/index';
import type { veld } from './client/index';

type Json = Record<string, any>;

const ITEM = { id: '00000000-0000-4000-8000-000000000001', item_label: 'Pen', price: '2.50', count: 1, total: '2.50', revision: '7' };
const seen: { url: string; method: string; headers: Record<string, string>; body?: string }[] = [];
let next: { status: number; body?: unknown } | Error = { status: 200, body: ITEM };

const fetchStub = async (url: string, init: veld.FetchInit) => {
  seen.push({ url, method: init.method, headers: init.headers as Record<string, string>, body: init.body as string | undefined });
  if (next instanceof Error) throw next;
  const text = next.body === undefined ? null : JSON.stringify(next.body);
  return new Response(text, { status: next.status, headers: { 'content-type': 'application/json' } });
};

const shop = new ShopClient({ baseUrl: 'http://shop.test', fetch: fetchStub as never, auth: { bearer: () => 'token-of-the-user' } });
const server = mcpServer({ shop }, { name: 'shop' });

async function rpc(method: string, params?: unknown): Promise<Json> {
  return (await server.handle({ jsonrpc: '2.0', id: 1, method, params })) as Json;
}

async function call(name: string, args?: unknown): Promise<Json> {
  return (await rpc('tools/call', { name, arguments: args }))['result'] as Json;
}

const header = (name: string): string | undefined => {
  const last = seen[seen.length - 1]!.headers;
  return Object.entries(last).find(([k]) => k.toLowerCase() === name)?.[1];
};

async function protocol(): Promise<void> {
  const hello = await rpc('initialize', { protocolVersion: '2025-06-18' });
  assert.equal(hello['result'].protocolVersion, '2025-06-18');
  assert.equal(hello['result'].serverInfo.name, 'shop');
  assert.equal((await rpc('initialize', { protocolVersion: '1999-01-01' }))['result'].protocolVersion, '2025-11-25');
  assert.deepEqual((await rpc('ping'))['result'], {});
  const names = ((await rpc('tools/list'))['result'].tools as Json[]).map((t) => t['name']);
  assert.deepEqual(names, ['Shop_find', 'Shop_add', 'Shop_change', 'Shop_pay']);
  assert.equal(mcpTools.length, 4);
  assert.equal((await rpc('resources/list'))['error'].code, -32601);
  assert.equal((await rpc('constructor'))['error'].code, -32601);
  assert.equal((await rpc('tools/call', { name: 'Shop_wipe' }))['error'].code, -32602, 'a hidden endpoint does not exist');
  assert.equal(((await server.handle({ id: 1 })) as Json)['error'].code, -32600);
  assert.equal(await server.handle({ jsonrpc: '2.0', method: 'notifications/initialized' }), null);
  assert.equal(await server.handle({ jsonrpc: '2.0', id: 4, result: {} }), null);
  assert.equal(seen.length, 0, 'nothing of this reaches the API');
}

async function calls(): Promise<void> {
  next = { status: 201, body: ITEM };
  const key = 'k-1';
  const body = { item_label: 'Pen', price: '2.50', revision: '0' };
  const added = await call('Shop_add', { body, idempotencyKey: key });
  assert.equal(added['isError'], false, JSON.stringify(added));
  assert.deepEqual(added['structuredContent'], ITEM, 'the answer is in wire form');
  assert.deepEqual(JSON.parse(added['content'][0].text), ITEM);
  const sent = JSON.parse(seen[seen.length - 1]!.body!) as Json;
  assert.equal(sent['item_label'], 'Pen');
  assert.ok(!('total' in sent), 'a derived field is not sent');
  assert.equal(header('authorization'), 'Bearer token-of-the-user');
  assert.equal(header('idempotency-key'), key);

  next = { status: 200, body: ITEM };
  await call('Shop_change', { id: ITEM.id, body, ifMatch: '7' });
  assert.equal(header('if-match'), '"7"');

  next = { status: 200, body: [ITEM] };
  const found = await call('Shop_find', { size: 'small', region: 'eu' });
  assert.ok(seen[seen.length - 1]!.url.endsWith('/shop/items?size=small'));
  assert.equal(header('x-region'), 'eu');
  assert.deepEqual(JSON.parse(found['content'][0].text), [ITEM]);
  assert.equal(found['structuredContent'], undefined, 'a list is not an object');

  next = { status: 204 };
  const paid = await call('Shop_pay', { id: ITEM.id, body: { kind: 'cash', given: '5' } });
  assert.equal(paid['content'][0].text, 'Done.', JSON.stringify(paid));
}

async function failures(): Promise<void> {
  const before = seen.length;
  const body = { item_label: 'Pen', price: '2.50', revision: '0' };
  const wrong = async (args: unknown): Promise<Json> => {
    const r = await call('Shop_add', args);
    assert.equal(r['isError'], true);
    return r['structuredContent'] as Json;
  };
  assert.match((await wrong({ body }))['message'], /missing: idempotencyKey/);
  assert.match((await wrong({ body, idempotencyKey: 'k', extra: 1 }))['message'], /no argument `extra`/);
  assert.equal((await wrong('text'))['error'], 'InvalidArguments');
  const long = await wrong({ body: { ...body, item_label: '' }, idempotencyKey: 'k' });
  assert.equal(long['error'], 'ValidationError');
  assert.equal(seen.length, before, 'the client refuses all of these itself');

  const problem = { type: Taken.sig, title: 'Taken', status: 409, operation: null, data: { by: 'Bob' } };
  next = { status: 409, body: problem };
  const taken = await wrong({ body, idempotencyKey: 'k' });
  assert.deepEqual([taken['error'], taken['status'], taken['data']], ['Taken', 409, { by: 'Bob' }]);

  next = { status: 502, body: { secret: 'stack trace' } };
  const bad = await wrong({ body, idempotencyKey: 'k' });
  assert.deepEqual(bad, { error: 'HttpError', status: 502 }, 'an unknown answer is not passed on');

  next = new Error('connect ECONNREFUSED 10.0.0.7');
  const lost = await wrong({ body, idempotencyKey: 'k' });
  assert.equal(lost['error'], 'TransportError');
  assert.ok(!JSON.stringify(lost).includes('10.0.0.7'), JSON.stringify(lost));
}

async function stdio(): Promise<void> {
  next = { status: 200, body: [{ ...ITEM, item_label: 'Füller' }] };
  const stdin = new PassThrough();
  let out = '';
  const done = serveMcp({ shop }, {}, { stdin, stdout: { write: (t: string) => (out += t) } });
  const line = Buffer.from(
    `{"jsonrpc":"2.0","id":"a","method":"tools/call","params":{"name":"Shop_find","arguments":{"size":"small","region":"Zürich"}}}\n\nnot json\n{"jsonrpc":"2.0","id":2,"method":"ping"}`,
  );
  // Cut inside the two bytes of the ü: the last line has no line break.
  const cut = line.indexOf('ü') + 1;
  stdin.write(line.subarray(0, cut));
  stdin.end(line.subarray(cut));
  await done;
  const replies = out.trimEnd().split('\n').map((l) => JSON.parse(l) as Json);
  assert.equal(replies.length, 3);
  const byId = (id: unknown): Json => replies.find((r) => r['id'] === id)!;
  assert.match(byId('a')['result'].content[0].text, /Füller/);
  assert.equal(byId(null)['error'].code, -32700);
  assert.deepEqual(byId(2)['result'], {});
}

async function main(): Promise<void> {
  await protocol();
  await calls();
  await failures();
  await stdio();
  console.log('mcp server ok');
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
