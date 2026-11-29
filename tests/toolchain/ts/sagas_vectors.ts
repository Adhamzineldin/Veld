// Every case of tests/rules/sagas/orchestrator.json through the generated orchestrator
// (spec/platform.md section 18): scripted clients, a fake clock and a `sleep` that does not wait.
// For each case the calls are compared in order with their idempotency keys, arguments and
// virtual times (`at_ms`), the status after every save, the final state, the answer, the hook and
// the number of restarts. The three cases whose key names a saga that exists go through the
// handler too: the conflict, the other fingerprint and the replay.
//
// The Rust test sets VELD_SAGA_CASES to the file of the cases and expects `./server` to be
// generated from the contract of tests/rules/sagas/checkout.veld (`HoldRequest` and
// `ChargeRequest` renamed) with the target option `sagas = "experimental"`.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { differences, runCase } from './sagas_world';
import type { SagaCase } from './sagas_world';

async function main(): Promise<void> {
  const path = process.env['VELD_SAGA_CASES'];
  assert.ok(path !== undefined, 'VELD_SAGA_CASES names the file of the cases');
  const cases = JSON.parse(readFileSync(path, 'utf8')) as SagaCase[];
  assert.equal(cases.length, 27, 'the vector file holds 27 cases');
  const failures: string[] = [];
  for (const c of cases) {
    const outcome = await runCase(c);
    const problems = differences(c, outcome);
    if (problems.length > 0) failures.push(`${c.name}:\n  ${problems.join('\n  ')}`);
  }
  assert.deepEqual(failures, [], `\n${failures.join('\n')}`);
  console.log(`sagas_vectors: ${cases.length} cases`);
}

main().catch((e: unknown) => {
  console.error(e);
  process.exit(1);
});
