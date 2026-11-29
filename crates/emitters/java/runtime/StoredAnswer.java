package dev.veld.runtime;

// #if not_messages_server
/**
 * An answer an {@link IdempotencyStore} keeps: what is sent again when the key comes back.
 *
 * @param status the HTTP status
 * @param body the bytes that were sent; empty for an answer without a body
 * @param contentType the {@code Content-Type}, or {@code null}
 * @param etag the {@code ETag}, or {@code null}
 * @param location the {@code Location}, or {@code null}
 */
public record StoredAnswer(int status, byte[] body, String contentType, String etag, String location) {}
// #endif
// #if messages_server
/**
 * An answer an {@link IdempotencyStore} keeps: what is sent again when the key comes back.
 *
 * @param status the HTTP status
 * @param body the bytes that were sent; empty for an answer without a body
 * @param contentType the {@code Content-Type}, or {@code null}
 * @param etag the {@code ETag}, or {@code null}
 * @param location the {@code Location}, or {@code null}
 * @param contentLanguage the {@code Content-Language} of the answer when a message of it came from a
 *     catalog, or {@code null}: a replay is sent in that language
 */
public record StoredAnswer(
    int status, byte[] body, String contentType, String etag, String location, String contentLanguage) {

  /** An answer without a language. */
  public StoredAnswer(int status, byte[] body, String contentType, String etag, String location) {
    this(status, body, contentType, etag, location, null);
  }
}
// #endif
