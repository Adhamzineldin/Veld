// An `allow` that cannot be decided fails closed (spec/rules.md sections 11.3 and 17.2): the
// argument reads a derived field without a value, or its evaluation fails. Expects `./server`
// generated from tests/toolchain/contract/derived/gated.veld.
import assert from 'node:assert/strict';
import http from 'node:http';
import type { AddressInfo } from 'node:net';
import * as srv from './server/index';

const ID = '00000000-0000-4000-8000-000000000001';
let calls = 0;

const impl: srv.GateService = {
  async absent() {
    calls += 1;
  },
  async whole() {
    calls += 1;
  },
  async ratio() {
    calls += 1;
  },
};

const hooks = {
  auth: { bearer: async (): Promise<srv.User | null> => ({ id: ID }) },
};

async function post(url: string, path: string, body: unknown): Promise<number> {
  const res = await fetch(`${url}${path}`, {
    method: 'POST',
    headers: { 'content-type': 'application/json', authorization: 'Bearer alice' },
    body: JSON.stringify(body),
  });
  await res.text();
  return res.status;
}

async function main(): Promise<void> {
  const server = http.createServer(srv.toNodeHttp(srv.createGateHandler(impl, hooks)));
  const url = await new Promise<string>((resolve) => {
    server.listen(0, '127.0.0.1', () => resolve(`http://127.0.0.1:${String((server.address() as AddressInfo).port)}`));
  });
  try {
    if (process.argv[2] === 'absent') {
      // The policy reads the derived field itself: the whole model is the argument.
      assert.equal(await post(url, '/gate/whole', { qty: 1 }), 403, 'a policy that reads an absent derived field denies');
      assert.equal(calls, 0, 'the handler is not reached');
      // The derived `next` has no value in a request: a skipped `allow` would permit.
      assert.equal(await post(url, '/gate/absent', { qty: 1 }), 403, 'an allow that reads an absent derived field denies');
      assert.equal(calls, 0, 'the handler is not reached');
    } else {
      // An argument that cannot be evaluated (100 / 0) denies; a value that can goes through.
      assert.equal(await post(url, '/gate/ratio', { qty: 0 }), 403, 'an allow whose argument fails denies');
      assert.equal(calls, 0, 'the handler is not reached');
      assert.equal(await post(url, '/gate/ratio', { qty: 4 }), 204, 'the same policy permits a value that can be built');
      assert.equal(calls, 1);
    }
  } finally {
    server.close();
  }
  console.log('derived gated ok');
}

main().catch((e: unknown) => {
  console.error(e);
  process.exit(1);
});
