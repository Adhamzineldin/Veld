// A `@tenant` member of a query object (spec/platform.md section 3 and 9.1) over the production
// handler of tests/toolchain/contract/platform_p1/tenancy_query.veld: a query that lacks the member
// is not a 422 and the handler sees none; one that carries it is kept as received and validated like
// any member (a value that is not a uuid is a 422); the application sets the tenant from the
// caller; a value of another tenant in the answer is never sent (500, one `onRuleViolation` event).
// Expects `./server` generated from that contract.
import assert from 'node:assert/strict';
import * as srv from './server/index';

const MINE = '00000000-0000-4000-8000-0000000000aa';
const OTHER = '00000000-0000-4000-8000-0000000000bb';
const ID = '00000000-0000-4000-8000-000000000001';

const principals: Record<string, { id: string; tenantId?: string }> = {
  mine: { id: '00000000-0000-4000-8000-0000000000c1', tenantId: MINE },
};

const seen: { filter?: srv.Filter; calls: number } = { calls: 0 };
const filterSeen = (): srv.Filter | undefined => seen.filter;
const events: srv.veld.RuleViolationEvent[] = [];
const failures: unknown[] = [];

// The handler answers one room: in the tenant the query carried, else in the caller's.
const impl: srv.FinderService = {
  list: async (req, ctx) => {
    seen.calls++;
    seen.filter = req.query;
    const who = ctx.principal as srv.User;
    const tenantId = (req.query.tenantId ?? who.tenantId) as string;
    return [{ id: ID, tenantId, title: req.query.title ?? 'none' }];
  },
};

function finder(extra: Record<string, unknown> = {}): srv.veld.VeldHandler {
  const hooks = {
    auth: { bearer: async (token: string) => principals[token] ?? null },
    onRuleViolation: (e: srv.veld.RuleViolationEvent) => events.push(e),
    onError: (err: unknown) => failures.push(err),
    ...extra,
  } as srv.FinderHooks;
  return srv.createFinderHandler(impl, hooks);
}

async function get(handler: srv.veld.VeldHandler, query: string): Promise<srv.veld.VeldResponse> {
  const res = await handler({ method: 'GET', path: '/finder', headers: { authorization: 'Bearer mine' }, query });
  assert.ok(res !== null, 'GET /finder matched no route');
  return res;
}

function json(res: srv.veld.VeldResponse): any {
  return typeof res.body === 'string' ? JSON.parse(res.body) : res.body;
}

async function run(extra: Record<string, unknown>, label: string): Promise<void> {
  const handler = finder(extra);

  // A query without the member: not a 422, and the handler sees none.
  seen.calls = 0;
  delete seen.filter;
  let res = await get(handler, 'title=a');
  assert.equal(res.status, 200, `${label}: a query without the tenant member is not a 422`);
  assert.equal(seen.calls, 1);
  assert.equal(filterSeen()?.tenantId, undefined, `${label}: the handler sees no tenant`);
  assert.equal(filterSeen()?.title, 'a');
  assert.equal(json(res)[0].tenantId, MINE, `${label}: the application sets the tenant from the caller`);

  // A query that carries the caller's own tenant: kept as received, answered.
  res = await get(handler, `tenantId=${MINE}&title=b`);
  assert.equal(res.status, 200, label);
  assert.equal(filterSeen()?.tenantId, MINE, `${label}: a member the query carries is kept as received`);

  // A query that carries another tenant: kept as received (no rule reads it), and what is answered
  // in that tenant is never sent.
  events.length = 0;
  res = await get(handler, `tenantId=${OTHER}&title=c`);
  assert.equal(filterSeen()?.tenantId, OTHER, `${label}: the other tenant reaches the handler as received`);
  assert.equal(res.status, 500, `${label}: a value of another tenant is never sent`);
  assert.ok(!JSON.stringify(res.body ?? '').includes(OTHER), `${label}: nothing of the other tenant in the body`);
  assert.equal(events.length, 1, `${label}: one violation event`);
  assert.equal(events[0]?.position, 'output');
  assert.equal(events[0]?.outcome, 'rejected');
}

async function main(): Promise<void> {
  await run({}, 'default');
  await run({ rules: { output: 'off' as const } }, 'rules output off');

  // Validated like any member: a value that is not a uuid is a 422 and the handler is not called.
  const handler = finder();
  seen.calls = 0;
  const res = await get(handler, 'tenantId=nope');
  assert.equal(res.status, 422, 'a tenant member that is not a uuid is validated');
  assert.equal(seen.calls, 0);
  assert.deepEqual(failures, []);

  console.log('tenancy_query_http: ok');
}

main().catch((err: unknown) => {
  console.error(err);
  process.exit(1);
});
