package dev.veld.runtime;

import java.util.concurrent.Callable;
import java.util.function.LongSupplier;

/**
 * What a test injects to drive the orchestrator without waiting (spec/platform.md section 18.1,
 * item 6): the clock, the wait between attempts and the bound of one call. Everything else the
 * options say is how a resumer behaves. An instance never changes; each {@code with} method returns
 * a copy.
 */
public final class SagaOptions {

  /** Waits {@code ms} milliseconds. */
  @FunctionalInterface
  public interface Sleeper {
    /** Waits. */
    void sleep(long ms) throws InterruptedException;
  }

  /** Runs one call and throws {@link SagaTimeout} when it has not answered within {@code ms}. */
  @FunctionalInterface
  public interface Limit {
    /**
     * Runs {@code call}, which answers the wire value of the success body ({@code null} for none).
     *
     * @throws SagaTimeout when the call did not answer in time
     */
    Json run(long ms, Callable<Json> call) throws Exception;
  }

  private static final long DEFAULT_LEASE_MS = 60_000L;
  private static final int DEFAULT_BATCH = 100;

  private final LongSupplier clock;
  private final Sleeper sleeper;
  private final Limit limit;
  private final String owner;
  private final Long leaseMs;
  private final Integer batch;

  private SagaOptions(
      LongSupplier clock, Sleeper sleeper, Limit limit, String owner, Long leaseMs, Integer batch) {
    this.clock = clock;
    this.sleeper = sleeper;
    this.limit = limit;
    this.owner = owner;
    this.leaseMs = leaseMs;
    this.batch = batch;
  }

  /** The defaults: the system clock, {@code Thread.sleep}, a worker thread and a timer for the bound of a call. */
  public static SagaOptions defaults() {
    return new SagaOptions(null, null, null, null, null, null);
  }

  /** The clock, in milliseconds since the epoch. Default: the system clock. */
  public SagaOptions withClock(LongSupplier value) {
    return new SagaOptions(value, sleeper, limit, owner, leaseMs, batch);
  }

  /** How the orchestrator waits between attempts. Default: {@code Thread.sleep}. */
  public SagaOptions withSleeper(Sleeper value) {
    return new SagaOptions(clock, value, limit, owner, leaseMs, batch);
  }

  /** How one call is bound by the end of its window. Default: the call runs on a worker thread that is interrupted when it runs out of time. */
  public SagaOptions withLimit(Limit value) {
    return new SagaOptions(clock, sleeper, value, owner, leaseMs, batch);
  }

  /** The name a resumer claims sagas under. Default: a random one. */
  public SagaOptions withOwner(String value) {
    return new SagaOptions(clock, sleeper, limit, value, leaseMs, batch);
  }

  /** How long a resumer keeps a saga it claimed, in milliseconds. Default 60000. */
  public SagaOptions withLeaseMs(long value) {
    return new SagaOptions(clock, sleeper, limit, owner, value, batch);
  }

  /** How many unfinished sagas one {@code resume} asks the store for. Default 100. */
  public SagaOptions withBatch(int value) {
    return new SagaOptions(clock, sleeper, limit, owner, leaseMs, value);
  }

  /** These options, with the members {@code other} sets over them. */
  SagaOptions over(SagaOptions other) {
    if (other == null) {
      return this;
    }
    return new SagaOptions(
        other.clock != null ? other.clock : clock,
        other.sleeper != null ? other.sleeper : sleeper,
        other.limit != null ? other.limit : limit,
        other.owner != null ? other.owner : owner,
        other.leaseMs != null ? other.leaseMs : leaseMs,
        other.batch != null ? other.batch : batch);
  }

  LongSupplier clock() {
    return clock != null ? clock : System::currentTimeMillis;
  }

  Sleeper sleeper() {
    return sleeper != null ? sleeper : Thread::sleep;
  }

  Limit limit() {
    return limit != null ? limit : Sagas::limitByThread;
  }

  String owner() {
    return owner;
  }

  long leaseMs() {
    return leaseMs != null ? leaseMs : DEFAULT_LEASE_MS;
  }

  int batch() {
    return batch != null ? batch : DEFAULT_BATCH;
  }
}
