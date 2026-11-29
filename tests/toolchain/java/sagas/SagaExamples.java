package veldtest;

/**
 * The 14 saga examples of tests/rules/endpoints/sagas.veld.pending through the generated
 * orchestrator. The Rust test turns each example into a script case with {@code
 * veld_rules::saga_example_case} (the script the example stands for, and what the reference
 * orchestrator did with it) and sets {@code VELD_SAGA_CASES} to the file. Each case is run like a
 * vector: the answer, the calls with their keys and arguments, the steps compensated ({@code expect
 * compensated}) and the hook ({@code expect stuck}) must be the reference's. {@code veld test --live}
 * skips a saga example, so this is how the examples reach a generated server. Prints {@code OK}.
 */
public final class SagaExamples {
  private SagaExamples() {}

  public static void main(String[] args) throws Exception {
    SagaVectors.runFile(14);
  }
}
