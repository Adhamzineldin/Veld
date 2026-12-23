package dev.veld.runtime

/**
 * Reconnects a stream after its connection failed. A typed error, a normal end and a close by the
 * caller never reconnect. The count of failures starts again when something arrives.
 */
public class Reconnect @JvmOverloads constructor(
    /** The wait before the first attempt; it doubles with every failure. */
    public val initialMillis: Long = 1_000,
    /** The longest wait. */
    public val maxMillis: Long = 30_000,
    /** How many attempts in a row may fail before the failure is raised. */
    public val retries: Int = 10,
) {
    internal fun delay(failures: Int): Long {
        var delay = initialMillis
        repeat(failures) { delay = minOf(maxMillis, delay * 2) }
        return minOf(delay, maxMillis)
    }
}
