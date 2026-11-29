package dev.veld.runtime;

import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.WeakHashMap;
import java.util.concurrent.Callable;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.FutureTask;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;
import java.util.function.LongSupplier;

/**
 * The orchestrator of the sagas (spec/platform.md sections 17 and 18): it runs the steps of a
 * {@link SagaPlan} in order and saves the state after every answer, repeats a call that got no
 * answer with the backoff of section 18.1, fails and undoes the steps in reverse order, learns what
 * a step that got no answer did, ends a saga that cannot be undone {@code STUCK}, and goes on with
 * the sagas a crash left unfinished ({@link #resume}).
 *
 * <p>It ports {@code veld_rules::saga}, the reference orchestrator, function for function. Time is
 * injected through {@link SagaOptions}, so a test drives it without waiting.
 *
 * <p>A saga that is started by a request runs <em>for as long as it takes</em>: the request waits for
 * the answer. It runs on a thread of its own, so that the deadline of the request ({@code @timeout}),
 * which interrupts the thread of the request, does not interrupt the saga: the client then gets
 * {@code 504} while the saga goes on, and the same key answers {@code 409} while it runs and the
 * saved answer afterwards.
 */
public final class Sagas {

  /** The first wait after a call that got no answer, in milliseconds. It doubles up to {@link #BACKOFF_MAX_MS}. */
  public static final long BACKOFF_START_MS = 200L;

  /** The longest wait between two attempts of a call, in milliseconds. */
  public static final long BACKOFF_MAX_MS = 5000L;

  /** The longest idempotency key of a call; a longer one is the SHA-256 of its text. */
  private static final int MAX_KEY = 255;

  /** The ids of the sagas a process is running, by store: a {@link #resume} in the same process leaves them alone. */
  private static final Map<SagaStore, Set<String>> ACTIVE = Collections.synchronizedMap(new WeakHashMap<>());

  private static final ExecutorService CALLS = Executors.newCachedThreadPool(r -> {
    Thread t = new Thread(r, "veld-saga-call");
    t.setDaemon(true);
    return t;
  });

  private Sagas() {}

  // -- the id and the keys (section 18.1, item 5) -----------------------------------------------

  /**
   * The id of a saga: the key of the caller, and for an endpoint whose keys are scoped to the
   * caller, 16 hex characters of the SHA-256 of the caller text, a dot and the key.
   */
  public static String sagaId(String caller, String key) {
    return caller == null ? key : digest(caller).substring(0, 16) + "." + key;
  }

  /**
   * The idempotency key of a call: {@code <id>.<step>} or {@code <id>.<step>.undo}; above 255
   * characters, the SHA-256 of that text.
   */
  public static String stepKey(String id, String step, boolean undo) {
    String text = undo ? id + "." + step + ".undo" : id + "." + step;
    return text.length() <= MAX_KEY ? text : digest(text);
  }

  /** The SHA-256 of {@code text} as 64 lower-case hex characters. */
  static String digest(String text) {
    try {
      byte[] bytes = MessageDigest.getInstance("SHA-256").digest(text.getBytes(StandardCharsets.UTF_8));
      StringBuilder out = new StringBuilder();
      for (byte b : bytes) {
        out.append(Character.forDigit((b >> 4) & 0xf, 16)).append(Character.forDigit(b & 0xf, 16));
      }
      return out.toString();
    } catch (NoSuchAlgorithmException e) {
      throw new IllegalStateException("SHA-256 is not available", e);
    }
  }

  // -- time (section 18.1, item 6) ---------------------------------------------------------------

  /** The default bound of a call: it runs on a worker thread that is interrupted when it runs out of time. */
  static Json limitByThread(long ms, Callable<Json> call) throws Exception {
    Future<Json> work = CALLS.submit(call);
    try {
      return work.get(Math.max(0L, ms), TimeUnit.MILLISECONDS);
    } catch (TimeoutException e) {
      work.cancel(true);
      throw new SagaTimeout();
    } catch (ExecutionException e) {
      Throwable cause = e.getCause();
      if (cause instanceof Exception exception) {
        throw exception;
      }
      if (cause instanceof Error error) {
        throw error;
      }
      throw new IllegalStateException(cause);
    } catch (InterruptedException e) {
      work.cancel(true);
      throw e;
    }
  }

  private record Time(
      LongSupplier clock, SagaOptions.Sleeper sleeper, SagaOptions.Limit limit, String owner, long leaseMs) {
    long now() {
      return clock.getAsLong();
    }

    /** The time and the claim of one orchestrator: the owner is the configured one, or a name of its own. */
    static Time of(SagaOptions options) {
      String owner = options.owner() != null ? options.owner() : "saga-" + UUID.randomUUID();
      return new Time(options.clock(), options.sleeper(), options.limit(), owner, options.leaseMs());
    }
  }

  /**
   * Thrown inside the orchestrator when the store refuses to renew the claim: another orchestrator
   * runs the saga, so this one stops and saves nothing more.
   */
  private static final class Lost extends Exception {
    private static final long serialVersionUID = 1L;

    Lost() {
      super("the claim on the saga was lost", null, false, false);
    }
  }

  /** Takes or renews the claim of the saga for one lease. False when another orchestrator holds it. */
  private static <C, P, F> boolean claimed(Run<C, P, F> run) throws Exception {
    return run.hooks.store().claim(run.state.id, run.time.owner(), run.time.now() + run.time.leaseMs());
  }

  // -- the run -----------------------------------------------------------------------------------

  private static final class Run<C, P, F> {
    final SagaPlan<C, P, F> plan;
    final SagaHooks<C> hooks;
    final Time time;
    final SagaState state;
    /** True from a restart until the forward steps are looked at again. */
    boolean restarted;

    Run(SagaPlan<C, P, F> plan, SagaHooks<C> hooks, Time time, SagaState state, boolean restarted) {
      this.plan = plan;
      this.hooks = hooks;
      this.time = time;
      this.state = state;
      this.restarted = restarted;
    }

    SagaPlan.Step<C, P, F> stepAt(int i) {
      return plan.steps().get(i);
    }

    SagaState.Step held(int i) {
      return state.steps.get(i);
    }
  }

  /** What one attempt, or all the attempts of a call, came to. */
  private sealed interface Got permits Ok, Declared, Gave, None, Late, Unbuildable {}

  private record Ok(Json value) implements Got {}

  private record Declared(SagaState.StepError error) implements Got {}

  /** The window ended without an answer; {@code attempted} says whether a call was made at all. */
  private record Gave(boolean attempted) implements Got {}

  private record None() implements Got {}

  /** An argument of the call cannot be built: no call was made. */
  private record Unbuildable() implements Got {}

  private record Late() implements Got {}

  private static <C, P, F> void save(Run<C, P, F> run) throws Exception {
    run.hooks.store().save(run.state.copy());
  }

  private static SagaState.StepError declaredError(VeldError e) {
    return new SagaState.StepError(e.title(), e.sig(), e.status(), e.dataWire());
  }

  /**
   * One attempt: an answer, a declared error below 500 (the step failed for good), or no answer (a
   * {@code 5xx}, a failure of the connection, a call that ran out of time).
   */
  private static <C, P, F> Got tryCall(Run<C, P, F> run, SagaPlan.Send<C> send, String key, long left)
      throws Exception {
    try {
      Json value = run.time.limit().run(left, () -> send.call(run.hooks.clients(), key));
      return new Ok(value instanceof Json.Null ? null : value);
    } catch (SagaTimeout e) {
      return new Late();
    } catch (VeldError e) {
      return e.status() < 500 ? new Declared(declaredError(e)) : new None();
    } catch (VeldHttpError e) {
      if (e.status() < 500) {
        return new Declared(new SagaState.StepError("Unexpected", "", e.status(), e.body()));
      }
      return new None();
    } catch (Exception e) {
      return new None();
    }
  }

  /**
   * Calls {@code call} until it answers or the clock reaches {@code windowEnd}. After a call that
   * got no answer the orchestrator waits 200 ms, then twice as long, up to 5 s; the wait is not cut
   * at the end of the window, a call in flight is.
   */
  private static <C, P, F> Got attempt(
      Run<C, P, F> run, int i, SagaPlan.Call<C, P, F> call, boolean undo, long windowEnd) throws Exception {
    String key = stepKey(run.state.id, run.stepAt(i).name(), undo);
    SagaPlan.Send<C> send;
    try {
      P params = run.plan.parametersOf(run.state.parameters);
      F steps = run.plan.valuesOf(run.state.values());
      send = call.invoke().prepare(params, steps);
    } catch (Exception e) {
      return new Unbuildable();
    }
    long delay = BACKOFF_START_MS;
    boolean attempted = false;
    while (run.time.now() < windowEnd) {
      // The claim is renewed before every call; when it is refused, another orchestrator has the saga.
      if (!claimed(run)) {
        throw new Lost();
      }
      attempted = true;
      Got got = tryCall(run, send, key, windowEnd - run.time.now());
      if (got instanceof Late) {
        return new Gave(attempted);
      }
      if (!(got instanceof None)) {
        return got;
      }
      run.time.sleeper().sleep(delay);
      delay = Math.min(delay * 2, BACKOFF_MAX_MS);
    }
    return new Gave(attempted);
  }

  private static <C, P, F> SagaState.Answer failureAnswer(Run<C, P, F> run, boolean compensated) {
    SagaState.StepError error = null;
    for (SagaState.Step s : run.state.steps) {
      if (s.name.equals(run.state.failedStep)) {
        error = s.error;
      }
    }
    if (compensated && error != null && run.plan.passes().contains(error.type())) {
      return new SagaState.Answer(error.status(), error.error(), error.data());
    }
    Json data = Json.object()
        .put("step", Json.of(run.state.failedStep == null ? "" : run.state.failedStep))
        .put("compensated", Json.of(compensated))
        .build();
    return new SagaState.Answer(run.plan.failedStatus(), "SagaFailed", data);
  }

  private static <C, P, F> void failStep(
      Run<C, P, F> run, int i, SagaState.StepStatus status, SagaState.StepError error) throws Exception {
    SagaState.Step held = run.held(i);
    held.status = status;
    if (error != null) {
      held.error = error;
    }
    run.state.failedStep = held.name;
    run.state.status = SagaState.Status.COMPENSATING;
    save(run);
  }

  private static <C, P, F> void complete(Run<C, P, F> run) throws Exception {
    SagaState.Step last = run.state.steps.isEmpty() ? null : run.state.steps.get(run.state.steps.size() - 1);
    Json held = last == null ? null : last.value;
    Json body = !run.plan.hasBody() || held == null ? null : held;
    run.state.answer = new SagaState.Answer(run.plan.status(), null, body);
    run.state.status = SagaState.Status.COMPLETED;
    save(run);
  }

  private static <C, P, F> boolean allDone(Run<C, P, F> run) {
    for (SagaState.Step s : run.state.steps) {
      if (s.status != SagaState.StepStatus.DONE) {
        return false;
      }
    }
    return true;
  }

  /** Runs the call of step {@code i}. False when the step failed and the saga now compensates, or the saga is over. */
  private static <C, P, F> boolean runStep(Run<C, P, F> run, int i) throws Exception {
    Got got = attempt(run, i, run.stepAt(i).call(), false, run.state.deadline);
    SagaState.Step held = run.held(i);
    if (got instanceof Ok ok) {
      held.status = SagaState.StepStatus.DONE;
      held.value = ok.value();
      if (allDone(run)) {
        complete(run);
        return false;
      }
      save(run);
      return true;
    }
    if (got instanceof Declared declared) {
      failStep(run, i, SagaState.StepStatus.FAILED, declared.error());
      return false;
    }
    // A call that was never made (an argument that cannot be built) failed for good: nothing to learn or undo.
    boolean attempted = got instanceof Gave gave && gave.attempted();
    failStep(run, i, attempted ? SagaState.StepStatus.UNKNOWN : SagaState.StepStatus.FAILED, null);
    return false;
  }

  private static <C, P, F> void forward(Run<C, P, F> run) throws Exception {
    if (run.restarted) {
      run.restarted = false;
      if (run.time.now() >= run.state.deadline) {
        // A saga that was down past its deadline fails at the step that was running: it may have been called.
        int at = -1;
        for (int i = 0; i < run.state.steps.size() && at < 0; i++) {
          if (run.held(i).status == SagaState.StepStatus.PENDING) {
            at = i;
          }
        }
        if (at < 0) {
          complete(run);
        } else {
          failStep(run, at, SagaState.StepStatus.UNKNOWN, null);
        }
        return;
      }
    }
    for (int i = 0; i < run.plan.steps().size(); i++) {
      if (run.held(i).status == SagaState.StepStatus.PENDING && !runStep(run, i)) {
        return;
      }
    }
    complete(run);
  }

  /** The saga needs a person: it is {@code STUCK}, and the hook is called. */
  private static <C, P, F> void stick(Run<C, P, F> run) throws Exception {
    run.state.answer = failureAnswer(run, false);
    run.state.status = SagaState.Status.STUCK;
    save(run);
    try {
      if (run.hooks.onSagaStuck() != null) {
        run.hooks.onSagaStuck().stuck(run.state.copy());
      }
    } catch (Exception e) {
      // A failing hook does not change the state: it stays stuck in the store.
    }
  }

  /** Repeats the call of a step that got no answer, with the same key, to learn what it did. False when the saga is stuck. */
  private static <C, P, F> boolean learn(Run<C, P, F> run, int i) throws Exception {
    Got got = attempt(run, i, run.stepAt(i).call(), false, run.time.now() + run.plan.timeoutMs());
    SagaState.Step held = run.held(i);
    if (got instanceof Ok ok) {
      held.status = SagaState.StepStatus.DONE;
      held.value = ok.value();
    } else if (got instanceof Declared declared) {
      held.status = SagaState.StepStatus.FAILED;
      held.error = declared.error();
    } else {
      stick(run);
      return false;
    }
    save(run);
    return true;
  }

  /** Runs the compensation of step {@code i}, if it has one. False when the saga is stuck. */
  private static <C, P, F> boolean undo(Run<C, P, F> run, int i) throws Exception {
    SagaPlan.Call<C, P, F> call = run.stepAt(i).compensate();
    if (call == null) {
      return true;
    }
    Got got = attempt(run, i, call, true, run.time.now() + run.plan.timeoutMs());
    if (!(got instanceof Ok)) {
      stick(run);
      return false;
    }
    run.held(i).status = SagaState.StepStatus.UNDONE;
    save(run);
    return true;
  }

  private static <C, P, F> void compensate(Run<C, P, F> run) throws Exception {
    for (int i = run.plan.steps().size() - 1; i >= 0; i--) {
      if (run.held(i).status == SagaState.StepStatus.UNKNOWN && !learn(run, i)) {
        return;
      }
      if (run.held(i).status == SagaState.StepStatus.DONE && !undo(run, i)) {
        return;
      }
    }
    run.state.answer = failureAnswer(run, true);
    run.state.status = SagaState.Status.COMPENSATED;
    save(run);
  }

  private static <C, P, F> void drive(Run<C, P, F> run) throws Exception {
    for (; ; ) {
      switch (run.state.status) {
        case RUNNING -> forward(run);
        case COMPENSATING -> compensate(run);
        case COMPLETED, COMPENSATED, STUCK -> {
          return;
        }
      }
    }
  }

  /** Marks the id as being run by this process, so a {@link #resume} here leaves it alone. False when it already is. */
  private static boolean enter(SagaStore store, String id) {
    Set<String> ids;
    synchronized (ACTIVE) {
      ids = ACTIVE.computeIfAbsent(store, k -> Collections.synchronizedSet(new HashSet<>()));
    }
    return ids.add(id);
  }

  private static void leave(SagaStore store, String id) {
    Set<String> ids = ACTIVE.get(store);
    if (ids != null) {
      ids.remove(id);
    }
  }

  // -- resuming after a crash (section 18, item 6) -----------------------------------------------

  /**
   * What a {@link #resume} did.
   *
   * @param resumed the ids of the sagas it went on with, in the order of the store
   * @param skipped how many unfinished sagas it left alone: another process claimed them, this one
   *     runs them, or no plan knows them
   */
  public record Report(List<String> resumed, int skipped) {}

  /**
   * Asks the store for the sagas that are {@code RUNNING} or {@code COMPENSATING}, claims each, and
   * goes on where the saved state ends: a {@code RUNNING} saga before its deadline repeats the step
   * that has no saved answer (its key is the same), one past its deadline fails. Nothing is saved
   * when a saga is picked up. Run it when the server starts and on an interval.
   *
   * @param plans the plans of the sagas, by the signature of their endpoint
   * @param hooks the hooks of the application
   * @param options options that override the ones of {@code hooks}, or {@code null}
   */
  public static Report resume(Map<String, SagaPlan<?, ?, ?>> plans, SagaHooks<?> hooks, SagaOptions options)
      throws Exception {
    SagaOptions merged = SagaOptions.defaults().over(hooks.options()).over(options);
    Time time = Time.of(merged);
    List<String> resumed = new ArrayList<>();
    int skipped = 0;
    for (SagaState listed : hooks.store().unfinished(merged.batch())) {
      SagaPlan<?, ?, ?> plan = plans.get(listed.operation);
      if (plan == null || !enter(hooks.store(), listed.id)) {
        skipped += 1;
        continue;
      }
      try {
        if (goOn(plan, hooks, time, listed)) {
          resumed.add(listed.id);
        } else {
          skipped += 1;
        }
      } finally {
        leave(hooks.store(), listed.id);
      }
    }
    return new Report(resumed, skipped);
  }

  /**
   * Claims the saga, reads it again (the listing may be old: one that has ended is left alone) and
   * runs it. False when it was left alone: another orchestrator holds it or runs it, or it has ended.
   */
  @SuppressWarnings("unchecked")
  private static <C, P, F> boolean goOn(SagaPlan<C, P, F> plan, SagaHooks<?> hooks, Time time, SagaState listed)
      throws Exception {
    Run<C, P, F> probe = new Run<>(plan, (SagaHooks<C>) hooks, time, listed.copy(), true);
    if (!claimed(probe)) {
      return false;
    }
    SagaState state = hooks.store().load(listed.id);
    if (state == null || state.status.ended()) {
      return false;
    }
    try {
      drive(new Run<>(plan, (SagaHooks<C>) hooks, time, state.copy(), true));
    } catch (Lost lost) {
      return false;
    }
    return true;
  }

  // -- the saga endpoint -------------------------------------------------------------------------

  /**
   * What a request for a saga asks.
   *
   * @param operation the signature of the saga endpoint
   * @param caller the text that stands for the caller when the keys are scoped to it, else {@code null}
   * @param key the idempotency key of the request
   * @param parameters the bound parameters, in wire form
   * @param fingerprint the fingerprint of the request (spec/rules.md section 11.9)
   */
  public record Request(String operation, String caller, String key, Json.Obj parameters, String fingerprint) {}

  /** What starting a saga for a request came to. */
  public sealed interface Start {

    /**
     * The id names a saga that exists and is not this request: another fingerprint or operation
     * ({@code running} is false), or the same request that has not ended ({@code running} is true).
     */
    record Conflict(boolean running) implements Start {}

    /** The saga of this request has ended: its saved answer is sent again. */
    record Replay(SagaState.Answer answer) implements Start {}

    /** The saga of this request ran, and ended with this answer. */
    record Ended(SagaState.Answer answer) implements Start {}
  }

  private static <C, P, F> SagaState newState(SagaPlan<C, P, F> plan, Request request, long now) {
    SagaState state = new SagaState();
    state.id = sagaId(request.caller(), request.key());
    state.operation = request.operation();
    state.scope = request.caller();
    state.fingerprint = request.fingerprint();
    state.status = SagaState.Status.RUNNING;
    state.parameters = request.parameters();
    state.deadline = now + plan.timeoutMs();
    for (SagaPlan.Step<C, P, F> step : plan.steps()) {
      state.steps.add(new SagaState.Step(step.name()));
    }
    return state;
  }

  /**
   * Looks the saga of a request up by its id. A new key creates it and runs it, and this method
   * returns when the saga ends. An id that exists is a conflict (other parameters, or still
   * running) or the saved answer.
   *
   * @throws Exception when the store fails, or the saga could not be run to its end (the
   *     orchestrator stops where it is; {@link #resume} goes on from there)
   */
  public static Start start(SagaPlan<?, ?, ?> plan, SagaHooks<?> hooks, Request request) throws Exception {
    return begin(plan, hooks, request);
  }

  @SuppressWarnings("unchecked")
  private static <C, P, F> Start begin(SagaPlan<C, P, F> plan, SagaHooks<?> given, Request request)
      throws Exception {
    SagaHooks<C> hooks = (SagaHooks<C>) given;
    Time time = Time.of(SagaOptions.defaults().over(hooks.options()));
    SagaState state = newState(plan, request, time.now());
    if (hooks.store().create(state.copy()) == SagaStore.Created.EXISTS) {
      SagaState held = hooks.store().load(state.id);
      if (held == null) {
        throw new IllegalStateException(request.operation() + ": the saga store lost the saga " + state.id);
      }
      if (!held.fingerprint.equals(state.fingerprint) || !held.operation.equals(state.operation)) {
        return new Start.Conflict(false);
      }
      if (held.answer == null || !held.status.ended()) {
        return new Start.Conflict(true);
      }
      return new Start.Replay(held.answer);
    }
    Run<C, P, F> run = new Run<>(plan, hooks, time, state, false);
    // The mark is set before the saga's thread starts: no resumer of this process can take the saga in between.
    enter(hooks.store(), state.id);
    boolean handedOver = false;
    try {
      if (!claimed(run)) {
        return new Start.Conflict(true);
      }
      handedOver = true;
      if (!runDetached(run)) {
        return new Start.Conflict(true);
      }
    } finally {
      if (!handedOver) {
        leave(hooks.store(), state.id);
      }
    }
    if (run.state.answer == null) {
      throw new IllegalStateException(request.operation() + ": the saga ended without an answer");
    }
    return new Start.Ended(run.state.answer);
  }

  /**
   * Runs the saga on a thread of its own and waits for it. The thread takes the mark of the saga
   * off when it ends. False when the saga was lost to another orchestrator on the way.
   */
  private static <C, P, F> boolean runDetached(Run<C, P, F> run) throws Exception {
    FutureTask<Boolean> task = new FutureTask<>(() -> {
      try {
        drive(run);
        return true;
      } catch (Lost lost) {
        return false;
      } finally {
        leave(run.hooks.store(), run.state.id);
      }
    });
    Thread thread = new Thread(task, "veld-saga-" + run.state.id);
    thread.setDaemon(true);
    try {
      thread.start();
    } catch (RuntimeException | Error e) {
      leave(run.hooks.store(), run.state.id);
      throw e;
    }
    try {
      return task.get();
    } catch (ExecutionException e) {
      Throwable cause = e.getCause();
      if (cause instanceof Exception exception) {
        throw exception;
      }
      throw new IllegalStateException("the saga " + run.state.id + " stopped", cause);
    } catch (InterruptedException e) {
      // The request was cancelled (its deadline passed): the saga goes on without it.
      Thread.currentThread().interrupt();
      throw e;
    }
  }

  /**
   * The store a service gets for the {@code idempotency} hook when its only keyed endpoints are
   * sagas: the router core asks for one, a saga endpoint never calls it.
   */
  public static IdempotencyStore unusedIdempotencyStore() {
    return new IdempotencyStore() {
      @Override
      public Begin begin(String scope, String key, String fingerprint) {
        throw new IllegalStateException("a saga endpoint does not use the IdempotencyStore");
      }

      @Override
      public void complete(String scope, String key, StoredAnswer answer) {
        throw new IllegalStateException("a saga endpoint does not use the IdempotencyStore");
      }

      @Override
      public void release(String scope, String key) {
        throw new IllegalStateException("a saga endpoint does not use the IdempotencyStore");
      }
    };
  }
}
