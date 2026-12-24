// A demo in two acts. Act 1: an agent books a room through the MCP server of the generated client.
// Act 2: an agent adds an endpoint to the contract through `veld mcp`, and the first agent uses it.
//
// Both agents are scripted: the same steps every time, no AI model, no key, no network after the
// first run. Everything they know comes from the two MCP servers, which are the real ones.
//
// Usage: node demo/agent-demo.mjs [--pause] [--veld <path of veld>] [--dir <a prepared copy>]
import assert from 'node:assert/strict';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { cpSync, existsSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { join, relative, resolve, sep } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const { values: options } = parseArgs({
  options: { pause: { type: 'boolean' }, veld: { type: 'string' }, dir: { type: 'string' } },
});
const example = fileURLToPath(new URL('..', import.meta.url));
const repository = resolve(example, '../..');
const work = resolve(options.dir ?? join(repository, 'target/agent-demo/bookings'));
const veld = findVeld();
const children = new Set();

// ---- telling the story --------------------------------------------------------------------

const title = (text) => console.log(`\n=== ${text} ===`);
const says = (text) => console.log(`  agent   ${text}`);
const calls = (name, args) => console.log(`  call    ${name} ${JSON.stringify(args)}`);
const answer = (text) => console.log(`  answer  ${text}`);

async function step(text) {
  if (options.pause) {
    const lines = createInterface({ input: process.stdin, output: process.stdout });
    await new Promise((next) => lines.question('\n[Enter] ', next));
    lines.close();
  }
  console.log(`\n--- ${text}`);
}

// ---- preparing ----------------------------------------------------------------------------

function findVeld() {
  const exe = process.platform === 'win32' ? 'veld.exe' : 'veld';
  const built = ['release', 'debug'].map((p) => join(repository, 'target', p, exe));
  const found = [options.veld && resolve(options.veld), ...built, exe].filter(Boolean);
  for (const path of found) {
    if (spawnSync(path, ['--version']).status === 0) return path;
  }
  throw new Error('no veld: run `cargo build -p veld --release` first, or give --veld <path>');
}

/** The demo changes the contract and the server, so it works on a copy that is new each time. */
function prepare() {
  if (options.dir) return;
  const skipped = new Set(['node_modules', 'dist', 'demo']);
  cpSync(example, work, {
    recursive: true,
    force: true,
    filter: (path) => !relative(example, path).split(sep).some((part) => skipped.has(part)),
  });
  for (const app of ['server', 'web']) {
    if (existsSync(join(work, app, 'node_modules'))) continue;
    console.log(`installing ${app} (the first time only)`);
    const shell = process.platform === 'win32';
    execFileSync(shell ? 'npm.cmd' : 'npm', ['ci', '--no-audit', '--no-fund'], { cwd: join(work, app), shell, stdio: 'inherit' });
  }
}

const git = (...args) => execFileSync('git', ['-c', 'user.name=demo', '-c', 'user.email=demo@example.com', '-c', 'commit.gpgsign=false', '-c', 'core.autocrlf=false', ...args], { cwd: work, stdio: ['ignore', 'pipe', 'ignore'] });

function freePort() {
  return new Promise((done) => {
    const probe = createServer().listen(0, '127.0.0.1', () => {
      const { port } = probe.address();
      probe.close(() => done(port));
    });
  });
}

function start(command, args, settings) {
  const child = spawn(command, args, settings);
  children.add(child);
  child.once('exit', () => children.delete(child));
  return child;
}

async function startServer(port) {
  const child = start(process.execPath, ['--import', 'tsx', 'src/main.ts'], {
    cwd: join(work, 'server'), env: { ...process.env, PORT: String(port) }, stdio: ['ignore', 'pipe', 'pipe'],
  });
  let errors = '';
  child.stderr.on('data', (text) => (errors += text));
  await new Promise((ready, failed) => {
    child.stdout.on('data', (text) => String(text).includes('listening') && ready());
    child.once('exit', () => failed(new Error(`the server ended:\n${errors}`)));
  });
  return child;
}

const stop = (child) => new Promise((done) => {
  child.once('exit', done);
  child.kill();
});

// ---- an MCP client, as an agent host has one -------------------------------------------------

class Tools {
  constructor(command, args, settings) {
    this.waiting = new Map();
    this.next = 0;
    this.child = start(command, args, { ...settings, stdio: ['pipe', 'pipe', 'inherit'] });
    this.child.once('exit', () => {
      for (const { reject } of this.waiting.values()) reject(new Error('the MCP server ended'));
    });
    createInterface({ input: this.child.stdout }).on('line', (line) => {
      const reply = JSON.parse(line);
      this.waiting.get(reply.id)?.resolve(reply);
      this.waiting.delete(reply.id);
    });
  }

  request(method, params = {}) {
    const id = ++this.next;
    return new Promise((resolve, reject) => {
      this.waiting.set(id, { resolve, reject });
      this.child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method, params })}\n`);
    });
  }

  async hello() {
    const { result } = await this.request('initialize', {
      protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'agent-demo', version: '1' },
    });
    this.child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', method: 'notifications/initialized' })}\n`);
    return result.serverInfo.name;
  }

  async list() {
    return (await this.request('tools/list')).result.tools;
  }

  async call(name, args = {}) {
    calls(name, args);
    const { result } = await this.request('tools/call', { name, arguments: args });
    const value = result.structuredContent ?? JSON.parse(result.content[0].text);
    return { refused: result.isError, value };
  }

  end() {
    return new Promise((done) => {
      this.child.once('exit', done);
      this.child.stdin.end();
    });
  }
}

const bookingTools = (port, token) => new Tools(process.execPath, ['--import', 'tsx', 'src/mcp.ts'], {
  cwd: join(work, 'web'), env: { ...process.env, VELD_BOOKINGS_URL: `http://127.0.0.1:${port}`, VELD_BOOKINGS_TOKEN: token },
});

// ---- act 1 ----------------------------------------------------------------------------------

const stay = { start: '2031-06-10T00:00:00Z', end: '2031-06-12T00:00:00Z' };

async function anAgentUsesTheApi(port) {
  title('Act 1: an agent uses the API');
  await step('It connects as Ann and reads the tools. Nobody wrote them: they come from the contract.');
  const ann = bookingTools(port, 'token-ann');
  answer(`connected to "${await ann.hello()}"`);
  const tools = await ann.list();
  answer(tools.map((t) => t.name.replace('Bookings_', '')).join(', '));
  const create = tools.find((t) => t.name === 'Bookings_createBooking');
  console.log(create.description.replace(/^/gm, '          '));
  assert.match(create.description, /RoomFull/);

  await step('"Book the double room for three people."');
  const rooms = (await ann.call('Bookings_listRooms')).value;
  const double = rooms.find((r) => r.name === 'Double room');
  const full = await ann.call('Bookings_createBooking', { body: { roomId: double.id, guests: 3, ...stay } });
  answer(`refused: ${full.value.error} ${JSON.stringify(full.value.data)}`);
  assert.equal(full.refused, true);
  assert.equal(full.value.error, 'RoomFull');

  await step('The refusal is data, not a sentence. It says how many fit, so the agent finds another room.');
  const larger = rooms.find((r) => !r.closed && r.capacity >= 3);
  says(`${double.name} sleeps ${full.value.data.capacity}; ${larger.name} sleeps ${larger.capacity}`);
  const booked = await ann.call('Bookings_createBooking', { body: { roomId: larger.id, guests: 3, ...stay } });
  assert.equal(booked.refused, false, JSON.stringify(booked.value));
  answer(`booked: ${booked.value.status}, ${booked.value.total}`);

  await step('It pays, and then pays again by mistake. The state machine of the contract stops it.');
  const payment = { id: booked.value.id, body: { amount: booked.value.total } };
  answer((await ann.call('Bookings_payBooking', payment)).value.status);
  const again = await ann.call('Bookings_payBooking', payment);
  answer(`refused: ${again.value.error} ${JSON.stringify(again.value.data)}`);
  assert.equal(again.value.error, 'InvalidTransition');

  await step('The agent of a suspended guest has the same tools, but not the same rights.');
  const eve = bookingTools(port, 'token-eve');
  await eve.hello();
  const denied = await eve.call('Bookings_createBooking', { body: { roomId: double.id, guests: 1, ...stay } });
  answer(`refused: ${denied.value.error}, "${denied.value.data.message}"`);
  assert.equal(denied.value.error, 'Forbidden');
  await Promise.all([ann.end(), eve.end()]);
}

// ---- act 2 ----------------------------------------------------------------------------------

/** What the agent writes, with a mistake in the name of the answer. */
const ENDPOINT = `
  /// Changes how many guests come. The room must be able to sleep them.
  post "/{id}/guests" changeGuests(id: uuid, body: GuestChange) -> 200 Bokking | RoomFull {
    fact booking: Booking = id
    fact room: Room = booking.roomId
    allow ManageBooking(user, booking)
    require body.guests <= room.capacity else RoomFull { capacity: room.capacity }
  }
`;
const MODEL = `/// The new size of a party.
model GuestChange {
  guests: int @min(1)
}

`;
const HANDLER = `
    async changeGuests({ body, booking }) {
      const changed: Booking = { ...booking, guests: body.guests };
      store.bookings.set(booking.id, changed);
      return changed;
    },
`;

function edit(path, before, text) {
  const file = join(work, path);
  const old = readFileSync(file, 'utf8').replaceAll('\r\n', '\n');
  assert.equal(old.split(before).length, 2, `"${before}" is not in ${path} exactly once`);
  writeFileSync(file, old.replace(before, () => text + before));
}

/** A fix is exact: the bytes to replace, and the text that must be there now. */
function apply(fix) {
  for (const { file, range, old_text, new_text } of fix.edits.toSorted((a, b) => b.range.start.offset - a.range.start.offset)) {
    const bytes = readFileSync(join(work, file));
    const [from, to] = [range.start.offset, range.end.offset];
    assert.equal(bytes.subarray(from, to).toString(), old_text);
    writeFileSync(join(work, file), Buffer.concat([bytes.subarray(0, from), Buffer.from(new_text), bytes.subarray(to)]));
  }
}

function checkImplementation() {
  console.log('  run     veld check --impl');
  const out = spawnSync(veld, ['check', '--impl', '--format', 'json'], { cwd: work, encoding: 'utf8' });
  return JSON.parse(out.stdout);
}

async function anAgentChangesTheContract() {
  title('Act 2: an agent changes the contract');
  await step('"A guest must be able to change the size of the party." It reads the contract first.');
  const tools = new Tools(veld, ['mcp'], { cwd: work });
  answer(`connected to "${await tools.hello()}": ${(await tools.list()).map((t) => t.name).join(', ')}`);
  const context = (await tools.call('context')).value;
  const service = context.result.packages.flatMap((p) => p.services)[0];
  answer(`service ${service.name}, ${service.endpoints.length} endpoints`);

  await step('It writes the endpoint, with a mistake. The check finds it and says how to repair it.');
  const contract = 'contracts/bookings.veld';
  edit(contract, '/// Hotel bookings. Every endpoint', MODEL);
  edit(contract, '\n  /// Cancels a booking', ENDPOINT);
  console.log(ENDPOINT.trimEnd().replace(/^/gm, '        '));
  const broken = (await tools.call('check')).value;
  assert.equal(broken.ok, false);
  const wrong = broken.diagnostics.find((d) => d.fixes.length > 0);
  answer(`${wrong.code} at ${wrong.file}:${wrong.range.start.line}: ${wrong.message}`);
  answer(`fix: ${JSON.stringify(wrong.fixes[0].edits.map((e) => `${e.old_text} -> ${e.new_text}`))}`);
  apply(wrong.fixes[0]);
  const repaired = (await tools.call('check')).value;
  assert.equal(repaired.ok, true, JSON.stringify(repaired.diagnostics));
  answer('the contract is correct');

  await step('Before it goes on: does the change break anybody?');
  const impact = (await tools.call('impact', { against: 'HEAD' })).value;
  assert.equal(impact.ok, true, JSON.stringify(impact.diagnostics));
  answer(`breaking: ${impact.result.breaking}, changes: ${impact.result.changes.length}`);
  for (const target of impact.result.files) answer(`${target.target}: ${target.files.length} generated files change`);
  assert.equal(impact.result.breaking, false);

  await step('It generates the server and the clients, and asks what is left to write by hand.');
  const generated = (await tools.call('generate')).value;
  assert.equal(generated.ok, true, JSON.stringify(generated));
  await tools.end();
  const missing = checkImplementation();
  assert.equal(missing.ok, false);
  for (const d of missing.diagnostics) answer(`${d.code} ${d.file}: ${d.message}`);
  assert.deepEqual(missing.diagnostics.map((d) => d.code), ['E1401']);

  await step('Only the business logic: no check of the caller, the room or the capacity.');
  edit('server/src/service.ts', '\n    async cancelBooking(', HANDLER);
  console.log(HANDLER.trimEnd());
  const done = checkImplementation();
  assert.equal(done.ok, true, JSON.stringify(done));
  answer('everything the contract declares is implemented');
}

async function theFirstAgentHasTheNewTool(port) {
  title('Epilogue: the first agent has the new tool');
  await step('The server starts again. Nobody told the agent of Ann about the endpoint.');
  const ann = bookingTools(port, 'token-ann');
  await ann.hello();
  const rooms = (await ann.call('Bookings_listRooms')).value;
  const { value: booking } = await ann.call('Bookings_createBooking', { body: { roomId: rooms[0].id, guests: 1, ...stay } });
  const changed = await ann.call('Bookings_changeGuests', { id: booking.id, body: { guests: 2 } });
  assert.equal(changed.value.guests, 2, JSON.stringify(changed.value));
  answer(`the party is ${changed.value.guests} now`);
  const refused = await ann.call('Bookings_changeGuests', { id: booking.id, body: { guests: 3 } });
  answer(`refused: ${refused.value.error} ${JSON.stringify(refused.value.data)}`);
  assert.equal(refused.value.error, 'RoomFull');
  await ann.end();
}

async function main() {
  prepare();
  git('init', '-q');
  git('add', 'contracts', 'veld.toml', 'server/src', 'web/src');
  git('commit', '-q', '--allow-empty', '-m', 'before the demo');
  const port = await freePort();
  const first = await startServer(port);
  await anAgentUsesTheApi(port);
  await stop(first);
  await anAgentChangesTheContract();
  const second = await startServer(port);
  await theFirstAgentHasTheNewTool(port);
  await stop(second);
  console.log('\ndemo ok');
}

main().catch((e) => {
  console.error(e);
  process.exitCode = 1;
}).finally(() => {
  for (const child of children) child.kill();
});
