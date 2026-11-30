package dev.veld.runtime;

import java.util.List;

/**
 * Where sagas live (spec/platform.md section 18). Implement it over a database; {@link
 * MemorySagaStore} is for tests. Every method may throw: a store that fails makes the request that
 * used it {@code 500 Internal}, and an orchestrator that cannot save stops where it is (the saga
 * is then found again by {@code resume}).
 */
public interface SagaStore {

  /** What {@link #create} says. */
  enum Created {
    /** The store did not know the id: it now holds the state. */
    CREATED,
    /** The id is known: the store is unchanged. */
    EXISTS
  }

  /**
   * Stores a new saga. It is atomic: of two requests for an id the store does not know, exactly
   * one gets {@link Created#CREATED}.
   */
  Created create(SagaState state) throws Exception;

  /** Replaces the state of the saga with the id of {@code state}. */
  void save(SagaState state) throws Exception;

  /** The state of the saga, or {@code null} when the store does not know the id. */
  SagaState load(String id) throws Exception;

  /** The sagas that are {@code RUNNING} or {@code COMPENSATING}, at most {@code limit}. */
  List<SagaState> unfinished(int limit) throws Exception;

  /**
   * Gives one orchestrator the saga until {@code untilMs} (milliseconds since the epoch), so two
   * processes that resume do not both run it. A store that cannot claim atomically may let a call
   * run twice, which the idempotency keys make harmless.
   *
   * @return whether {@code owner} holds the saga now
   */
  boolean claim(String id, String owner, long untilMs) throws Exception;
}
