package dev.veld.runtime;

import java.util.Objects;

/**
 * What the application gives the orchestrator of a service (spec/platform.md section 18): where the
 * sagas live, the clients the steps call, and the hook of a saga that ends {@code STUCK}.
 *
 * <p>The clients are the ones of the runtime config ({@code <Target>Clients.create}), with the
 * application's own credentials: the orchestrator never forwards the caller's, because a saga that
 * is resumed after a crash has none.
 *
 * @param <C> the type of the clients: {@code <Target>Clients}
 * @param store where the sagas live
 * @param clients the clients of the services the steps call
 * @param onSagaStuck called once when a saga ends {@code STUCK}: it needs a person; the state stays in the store; may be {@code null}
 * @param options the clock, the wait and the bound of a call; {@code null} for the defaults
 */
public record SagaHooks<C>(SagaStore store, C clients, Stuck onSagaStuck, SagaOptions options) {

  /** The hook of a saga that is stuck. */
  @FunctionalInterface
  public interface Stuck {
    /** Called with a copy of the state. A failing hook does not change the state. */
    void stuck(SagaState state) throws Exception;
  }

  /** Creates the hooks. */
  public SagaHooks {
    Objects.requireNonNull(store, "store");
    Objects.requireNonNull(clients, "clients");
  }

  /** Hooks with the default options and no hook for a stuck saga. */
  public SagaHooks(SagaStore store, C clients) {
    this(store, clients, null, null);
  }

  /** The same hooks with another hook for a stuck saga. */
  public SagaHooks<C> withOnSagaStuck(Stuck hook) {
    return new SagaHooks<>(store, clients, hook, options);
  }

  /** The same hooks with other options. */
  public SagaHooks<C> withOptions(SagaOptions value) {
    return new SagaHooks<>(store, clients, onSagaStuck, value);
  }
}
