// The 14 saga examples of tests/rules/endpoints/sagas.veld.pending through the generated
// orchestrator. The Rust test turns each example into a script case with
// `veld_rules::saga_example_case` (the script the example stands for, and what the reference
// orchestrator did with it) and sets VELD_SAGA_CASES to the file. Each case is run like a vector:
// the answer, the calls with their keys and arguments, the steps compensated (`expect compensated`)
// and the hook (`expect stuck`) must be the reference's. `veld test --live` skips a saga example,
// so this is how the examples reach a generated server.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { differences, runCase } from './sagas_world';
import type { SagaCase } from './sagas_world';

async function main(): Promise<void> {
  const path = process.env['VELD_SAGA_CASES'];
  assert.ok(path !== undefined, 'VELD_SAGA_CASES names the file of the cases');
  const cases = JSON.parse(readFileSync(path, 'utf8')) as SagaCase[];
  assert.equal(cases.length, 14, 'the pending contract holds 14 saga examples');
  const failures: string[] = [];
  for (const c of cases) {
    const problems = differences(c, await runCase(c));
    if (problems.length > 0) failures.push(`${c.name}:\n  ${problems.join('\n  ')}`);
  }
  assert.deepEqual(failures, [], `\n${failures.join('\n')}`);
  console.log(`sagas_examples: ${cases.length} examples`);
}

main().catch((e: unknown) => {
  console.error(e);
  process.exit(1);
});
