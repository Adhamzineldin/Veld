package dev.veld.runtime;

/**
 * Thrown by a {@link SagaOptions.Limit} when its call did not answer in time: the call counts as no
 * answer. It is unchecked so that it passes through the clients.
 */
public final class SagaTimeout extends RuntimeException {
  private static final long serialVersionUID = 1L;

  /** Creates the error. */
  public SagaTimeout() {
    super("the call did not answer in time", null, false, false);
  }
}
