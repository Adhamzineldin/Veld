// The tenant of the flag context (spec/platform.md section 11, spec/targets/typescript.md section 5j):
// the provider is asked with the caller's tenant text, the text the tenant check compares (a `uuid`
// in lower case), and with no tenant for a caller that has none. Expects `./server` generated from
// tests/toolchain/contract/platform_p2/flags_tenant.veld.
import assert from 'node:assert/strict';
import * as srv from './server/index';

const ID = '00000000-0000-4000-8000-000000000001';
const TENANT = '00000000-0000-4000-8000-0000000000ab';

const contexts: srv.veld.FlagContext[] = [];

const handler = srv.createRoomsHandler(
  {
    async bookRoom(req) {
      return req.room;
    },
  },
  {
    facts: { async room() { return { id: ID, open: true }; } },
    flags: {
      isOn(_name: string, context: srv.veld.FlagContext): boolean {
        contexts.push(context);
        return true;
      },
    },
    auth: {
      bearer: async (token) => (token === 'none' ? { id: ID } : { id: ID, tenantId: token.toUpperCase() }),
    },
  },
);

async function book(token: string): Promise<number> {
  const res = await handler({ method: 'POST', path: `/rooms/${ID}/book`, headers: { authorization: `Bearer ${token}` } });
  return res?.status ?? 0;
}

async function main(): Promise<void> {
  assert.equal(await book(TENANT), 201);
  assert.equal(await book('none'), 201);
  assert.equal(contexts.length, 2, 'one reading per request');
  assert.equal(contexts[0]?.tenant, TENANT, 'the tenant is the text the tenant check compares');
  assert.equal(contexts[1]?.tenant, undefined, 'a caller without a tenant has none');
  assert.ok('tenant' in (contexts[0] ?? {}) && !('tenant' in (contexts[1] ?? {})), 'absent, not undefined');
  assert.ok((contexts[0]?.operation ?? '').length > 0);
  console.log('flags_tenant: ok');
}

main().catch((err: unknown) => {
  console.error(err);
  process.exit(1);
});
