package dev.veld.runtime;

import java.util.List;
import java.util.Map;
import java.util.function.Function;

/**
 * The plan the generator writes for one saga endpoint: its steps, the calls of each and of its
 * compensation, the timeout and the errors that pass through. It is also the {@link
 * ServerEndpoint.Invoker} of the endpoint: a saga has no implementation, the orchestrator ({@link
 * Sagas}) answers it, so calling the plan as an invoker is a programming error.
 *
 * @param <C> the clients ({@code <Target>Clients})
 * @param <P> the parameters of the saga as the application reads them (the request record)
 * @param <F> the values the steps answered, by step name ({@code <Endpoint>Steps})
 */
public final class SagaPlan<C, P, F> implements ServerEndpoint.Invoker {

  /** Builds the arguments of one call, apart from making it. */
  @FunctionalInterface
  public interface Invoke<C, P, F> {
    /**
     * Builds the arguments of the endpoint of a step, or of its compensation. It throws when an
     * argument cannot be built (an evaluation error, a value that cannot be encoded): the step then
     * fails at once and no call is made (spec/platform.md section 18.1, item 13).
     *
     * @param params the parameters of the saga
     * @param steps the values of the steps that answered
     * @return what makes the call
     */
    Send<C> prepare(P params, F steps) throws Exception;
  }

  /** Makes one call through the clients, with the idempotency key of the call. */
  @FunctionalInterface
  public interface Send<C> {
    /**
     * Calls the endpoint.
     *
     * @param clients the clients of the application
     * @param key the idempotency key of this call
     * @return the wire value of the success body, {@code null} for a call without a body
     */
    Json call(C clients, String key) throws Exception;
  }

  /**
   * One call: the service and endpoint (for the records) and how to make it.
   *
   * @param service the name of the service
   * @param endpoint the name of the endpoint
   * @param invoke builds the arguments of the call
   */
  public record Call<C, P, F>(String service, String endpoint, Invoke<C, P, F> invoke) {}

  /**
   * One step.
   *
   * @param name the name of the step
   * @param call the call
   * @param compensate the call that undoes the step, or {@code null}
   */
  public record Step<C, P, F>(String name, Call<C, P, F> call, Call<C, P, F> compensate) {}

  private final String operation;
  private final long timeoutMs;
  private final Function<Json.Obj, P> parameters;
  private final Function<Map<String, Json>, F> values;
  private final List<Step<C, P, F>> steps;
  private final Map<String, String> errors;
  private final List<String> passes;
  private final int failedStatus;
  private final boolean hasBody;
  private final int status;

  /**
   * Creates a plan.
   *
   * @param operation the signature of the saga endpoint
   * @param timeoutMs the time from the start within which the last step must have answered
   * @param parameters reads the saga's parameters, in wire form, as the application sees them
   * @param values builds the values of the steps from their wire form, by step name
   * @param steps the steps, in order
   * @param errors the signature of each error declaration the answer can hold, by name: {@code
   *     SagaFailed} and the errors the saga passes
   * @param passes the signatures of the errors that pass through when a step answers them
   * @param failedStatus the status of {@code SagaFailed}
   * @param hasBody whether the success answer has a body
   * @param status the status of the success answer
   */
  public SagaPlan(
      String operation,
      long timeoutMs,
      Function<Json.Obj, P> parameters,
      Function<Map<String, Json>, F> values,
      List<Step<C, P, F>> steps,
      Map<String, String> errors,
      List<String> passes,
      int failedStatus,
      boolean hasBody,
      int status) {
    this.operation = operation;
    this.timeoutMs = timeoutMs;
    this.parameters = parameters;
    this.values = values;
    this.steps = List.copyOf(steps);
    this.errors = Map.copyOf(errors);
    this.passes = List.copyOf(passes);
    this.failedStatus = failedStatus;
    this.hasBody = hasBody;
    this.status = status;
  }

  @Override
  public Json call(Json.Obj params, RequestContext ctx) {
    throw new IllegalStateException(operation + ": a saga endpoint has no implementation: the orchestrator answers it");
  }

  /** The signature of the saga endpoint. */
  public String operation() {
    return operation;
  }

  long timeoutMs() {
    return timeoutMs;
  }

  P parametersOf(Json.Obj wire) {
    return parameters.apply(wire);
  }

  F valuesOf(Map<String, Json> wire) {
    return values.apply(wire);
  }

  List<Step<C, P, F>> steps() {
    return steps;
  }

  /** The signature of the error declaration called {@code name}, or {@code null}. */
  String errorSig(String name) {
    return errors.get(name);
  }

  List<String> passes() {
    return passes;
  }

  int failedStatus() {
    return failedStatus;
  }

  boolean hasBody() {
    return hasBody;
  }

  int status() {
    return status;
  }
}
