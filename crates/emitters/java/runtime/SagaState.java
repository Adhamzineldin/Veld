package dev.veld.runtime;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * The state of one saga instance (spec/platform.md section 18): plain data, the same members in
 * every target. A {@link SagaStore} keeps it and the orchestrator saves it after every answer.
 *
 * <p>Parameters and the values of the steps are kept in wire form ({@link Json}), not as the
 * application's own types: a store can write them as they are, and a saga that is resumed by
 * another process reads the same bytes. {@link #toJson()} and {@link #fromJson(Json)} turn the
 * state into a JSON object and back, for a store that keeps documents.
 */
public final class SagaState {

  /** The status of a saga. */
  public enum Status {
    /** The steps run forward. */
    RUNNING("running"),
    /** A step failed: the steps that succeeded are being undone. */
    COMPENSATING("compensating"),
    /** Every step answered. */
    COMPLETED("completed"),
    /** The saga failed and everything that had to be undone was undone. */
    COMPENSATED("compensated"),
    /** A compensation could not be made: the saga needs a person. */
    STUCK("stuck");

    private final String wire;

    Status(String wire) {
      this.wire = wire;
    }

    /** The name in the stored state. */
    public String wire() {
      return wire;
    }

    /** Whether the saga is over and has its answer. */
    public boolean ended() {
      return this == COMPLETED || this == COMPENSATED || this == STUCK;
    }

    static Status of(String wire) {
      for (Status s : values()) {
        if (s.wire.equals(wire)) {
          return s;
        }
      }
      throw new IllegalArgumentException("unknown saga status `" + wire + "`");
    }
  }

  /** The status of one step. */
  public enum StepStatus {
    /** Not started, or started and not answered (a step that was running when the process stopped). */
    PENDING("pending"),
    /** The call answered a success. */
    DONE("done"),
    /** The call failed for good, or was never made. */
    FAILED("failed"),
    /** The call got no answer: it may have happened. */
    UNKNOWN("unknown"),
    /** The compensation was made. */
    UNDONE("undone");

    private final String wire;

    StepStatus(String wire) {
      this.wire = wire;
    }

    /** The name in the stored state. */
    public String wire() {
      return wire;
    }

    static StepStatus of(String wire) {
      for (StepStatus s : values()) {
        if (s.wire.equals(wire)) {
          return s;
        }
      }
      throw new IllegalArgumentException("unknown saga step status `" + wire + "`");
    }
  }

  /**
   * The error a step answered.
   *
   * @param error the name of the declaration, or {@code Unexpected} for an answer nobody declared
   * @param type the signature of the declaration, empty for an undeclared answer
   * @param status the HTTP status
   * @param data the fields in wire form, or {@code null}
   */
  public record StepError(String error, String type, int status, Json data) {}

  /**
   * What the saga answered, as the store keeps it for the key of the caller.
   *
   * @param status the HTTP status
   * @param error the name of the error, {@code null} for a success
   * @param body the body in wire form, {@code null} for an answer without a body
   */
  public record Answer(int status, String error, Json body) {}

  /** One step of the saga. */
  public static final class Step {
    /** The name of the step. */
    public final String name;

    /** Where the step is. */
    public StepStatus status = StepStatus.PENDING;

    /** The wire value of the success body, present from {@code DONE} on; {@code null} for a call without a body. */
    public Json value;

    /** The error, present when the step is {@code FAILED} by a declared error. */
    public StepError error;

    /** Creates a pending step. */
    public Step(String name) {
      this.name = name;
    }

    Step copy() {
      Step out = new Step(name);
      out.status = status;
      out.value = value;
      out.error = error;
      return out;
    }
  }

  /** The id of the saga: the key of the caller, in its scope. */
  public String id;

  /** The signature of the operation. */
  public String operation;

  /** The caller, for an endpoint whose keys are scoped to it; {@code null} otherwise. */
  public String scope;

  /** The fingerprint of the request (spec/rules.md section 11.9). */
  public String fingerprint;

  /** Where the saga is. */
  public Status status = Status.RUNNING;

  /** The bound parameters, in wire form, by parameter name. */
  public Json.Obj parameters = new Json.Obj(Map.of());

  /** The time by which the last step must have answered, in milliseconds since the epoch. */
  public long deadline;

  /** The steps, in order. */
  public List<Step> steps = new ArrayList<>();

  /** The step that failed, {@code null} while none has. */
  public String failedStep;

  /** The answer, {@code null} until the saga is over. */
  public Answer answer;

  /** Creates an empty state. */
  public SagaState() {}

  /** A deep copy: a store keeps copies, so a state that was saved does not change behind its back. */
  public SagaState copy() {
    SagaState out = new SagaState();
    out.id = id;
    out.operation = operation;
    out.scope = scope;
    out.fingerprint = fingerprint;
    out.status = status;
    out.parameters = parameters;
    out.deadline = deadline;
    for (Step s : steps) {
      out.steps.add(s.copy());
    }
    out.failedStep = failedStep;
    out.answer = answer;
    return out;
  }

  private static Json text(String value) {
    return value == null ? Json.NULL : Json.of(value);
  }

  private static Json orNull(Json value) {
    return value == null ? Json.NULL : value;
  }

  /** The state as a JSON object with the members of the spec. */
  public Json.Obj toJson() {
    List<Json> listed = new ArrayList<>();
    for (Step s : steps) {
      Json.Builder b = Json.object().put("name", Json.of(s.name)).put("status", Json.of(s.status.wire()));
      if (s.value != null) {
        b.put("value", s.value);
      }
      if (s.error != null) {
        b.put("error", errorJson(s.error));
      }
      listed.add(b.build());
    }
    Json.Builder out = Json.object()
        .put("id", Json.of(id))
        .put("operation", Json.of(operation))
        .put("scope", text(scope))
        .put("fingerprint", Json.of(fingerprint))
        .put("status", Json.of(status.wire()))
        .put("parameters", parameters)
        .put("deadline", Json.of(deadline))
        .put("steps", Json.array(listed))
        .put("failedStep", text(failedStep));
    out.put("answer", answer == null ? Json.NULL : answerJson(answer));
    return out.build();
  }

  private static Json errorJson(StepError e) {
    return Json.object()
        .put("error", Json.of(e.error()))
        .put("type", Json.of(e.type()))
        .put("status", Json.of((long) e.status()))
        .put("data", orNull(e.data()))
        .build();
  }

  private static Json answerJson(Answer a) {
    return Json.object()
        .put("status", Json.of((long) a.status()))
        .put("error", text(a.error()))
        .put("body", orNull(a.body()))
        .build();
  }

  /** Reads a state written by {@link #toJson()}. */
  public static SagaState fromJson(Json json) {
    if (!(json instanceof Json.Obj obj)) {
      throw new IllegalArgumentException("a saga state is a JSON object");
    }
    SagaState out = new SagaState();
    out.id = str(obj.get("id"));
    out.operation = str(obj.get("operation"));
    out.scope = str(obj.get("scope"));
    out.fingerprint = str(obj.get("fingerprint"));
    out.status = Status.of(str(obj.get("status")));
    out.parameters = obj.get("parameters") instanceof Json.Obj p ? p : new Json.Obj(Map.of());
    out.deadline = obj.get("deadline") instanceof Json.Num n ? (long) n.value() : 0L;
    if (obj.get("steps") instanceof Json.Arr list) {
      for (Json item : list.items()) {
        out.steps.add(stepOf(item));
      }
    }
    out.failedStep = str(obj.get("failedStep"));
    if (obj.get("answer") instanceof Json.Obj a) {
      Json body = a.get("body");
      out.answer = new Answer(
          a.get("status") instanceof Json.Num n ? (int) n.value() : 0,
          str(a.get("error")),
          body instanceof Json.Null ? null : body);
    }
    return out;
  }

  private static Step stepOf(Json item) {
    if (!(item instanceof Json.Obj o)) {
      throw new IllegalArgumentException("a saga step is a JSON object");
    }
    Step step = new Step(str(o.get("name")));
    step.status = StepStatus.of(str(o.get("status")));
    Json value = o.get("value");
    step.value = value == null || value instanceof Json.Null ? null : value;
    if (o.get("error") instanceof Json.Obj e) {
      Json data = e.get("data");
      step.error = new StepError(
          str(e.get("error")),
          str(e.get("type")),
          e.get("status") instanceof Json.Num n ? (int) n.value() : 0,
          data == null || data instanceof Json.Null ? null : data);
    }
    return step;
  }

  private static String str(Json json) {
    return json instanceof Json.Str s ? s.value() : null;
  }

  /** The values of the steps that have one, by step name, in wire form. */
  public Map<String, Json> values() {
    Map<String, Json> out = new LinkedHashMap<>();
    for (Step s : steps) {
      if (s.value != null && !(s.value instanceof Json.Null)) {
        out.put(s.name, s.value);
      }
    }
    return out;
  }
}
