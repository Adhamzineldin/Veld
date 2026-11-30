package dev.veld.runtime;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.function.LongSupplier;

/**
 * A {@link SagaStore} in memory, for tests. It keeps copies, so a state that was saved does not
 * change behind its back, honours claims against its clock, and is safe to share between threads.
 */
public final class MemorySagaStore implements SagaStore {

  private record Claim(String owner, long until) {}

  private final Map<String, SagaState> entries = new LinkedHashMap<>();
  private final Map<String, Claim> claims = new HashMap<>();
  private final LongSupplier clock;

  /** Creates an empty store that reads the system clock. */
  public MemorySagaStore() {
    this(System::currentTimeMillis);
  }

  /** Creates an empty store whose claims expire by {@code clock} (milliseconds since the epoch). */
  public MemorySagaStore(LongSupplier clock) {
    this.clock = clock;
  }

  @Override
  public synchronized Created create(SagaState state) {
    if (entries.containsKey(state.id)) {
      return Created.EXISTS;
    }
    entries.put(state.id, state.copy());
    return Created.CREATED;
  }

  @Override
  public synchronized void save(SagaState state) {
    entries.put(state.id, state.copy());
  }

  @Override
  public synchronized SagaState load(String id) {
    SagaState held = entries.get(id);
    return held == null ? null : held.copy();
  }

  @Override
  public synchronized List<SagaState> unfinished(int limit) {
    List<SagaState> out = new ArrayList<>();
    for (SagaState state : entries.values()) {
      if (out.size() >= limit) {
        break;
      }
      if (!state.status.ended()) {
        out.add(state.copy());
      }
    }
    return out;
  }

  @Override
  public synchronized boolean claim(String id, String owner, long untilMs) {
    Claim held = claims.get(id);
    if (held != null && !held.owner().equals(owner) && held.until() > clock.getAsLong()) {
      return false;
    }
    claims.put(id, new Claim(owner, untilMs));
    return true;
  }
}
