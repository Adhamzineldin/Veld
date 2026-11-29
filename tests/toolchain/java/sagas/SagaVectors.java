package veldtest;

import gen.b.runtime.Json;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;

/**
 * Every case of tests/rules/sagas/orchestrator.json through the generated orchestrator
 * (spec/platform.md section 18): the real generated clients over scripted answers, a fake clock and a
 * sleeper that does not wait. For each case the calls are compared in order with their idempotency
 * keys, arguments and virtual times ({@code at_ms}), the status after every save, the final state, the
 * answer, the hook and the number of restarts. The three cases whose key names a saga that exists go
 * through the handler too: the conflict, the other fingerprint and the replay.
 *
 * <p>The Rust test sets {@code VELD_SAGA_CASES} to the file of the cases and expects {@code gen.b}
 * to be generated from the contract of tests/rules/sagas/checkout.veld ({@code HoldRequest} and
 * {@code ChargeRequest} renamed) with the target option {@code sagas = "experimental"}. Prints
 * {@code OK} when every case holds.
 */
public final class SagaVectors {
  private SagaVectors() {}

  /** Runs the cases of the file named by {@code VELD_SAGA_CASES}; {@code count} is how many it must hold. */
  static void runFile(int count) throws Exception {
    String path = System.getenv("VELD_SAGA_CASES");
    if (path == null) {
      throw new AssertionError("VELD_SAGA_CASES names the file of the cases");
    }
    List<Json> cases = Json.parse(Files.readString(Path.of(path))).asArray().items();
    if (cases.size() != count) {
      throw new AssertionError("the file holds " + cases.size() + " cases, not " + count);
    }
    List<String> failures = new ArrayList<>();
    for (Json item : cases) {
      Json.Obj c = item.asObject();
      List<String> problems = SagaWorld.differences(c, SagaWorld.run(c));
      if (!problems.isEmpty()) {
        failures.add(SagaWorld.str(c.get("name")) + ":\n  " + String.join("\n  ", problems));
      }
    }
    if (!failures.isEmpty()) {
      throw new AssertionError("\n" + String.join("\n", failures));
    }
    System.out.println("OK " + cases.size() + " cases");
  }

  public static void main(String[] args) throws Exception {
    runFile(29);
  }
}
