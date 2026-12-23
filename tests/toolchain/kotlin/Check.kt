package veldtest

import java.util.concurrent.CompletableFuture
import kotlin.coroutines.Continuation
import kotlin.coroutines.EmptyCoroutineContext
import kotlin.coroutines.startCoroutine

/** The assertions of the test programs: a failed one ends the program with an error. */
fun check(condition: Boolean, what: String) {
    if (!condition) throw AssertionError(what)
}

fun <T> equal(expected: T, actual: T, what: String) {
    if (expected != actual) throw AssertionError("$what\n  expected: $expected\n  actual:   $actual")
}

/** Runs [body], which must throw a [T]. */
inline fun <reified T : Throwable> thrown(what: String, body: () -> Any?): T {
    val outcome = runCatching(body)
    val e = outcome.exceptionOrNull() ?: throw AssertionError("$what: got ${outcome.getOrNull()}, no exception")
    return e as? T ?: throw AssertionError("$what: expected ${T::class.java.name}, got $e", e)
}

/** Runs a `suspend` function with the standard library only, and waits for it. */
fun <T> await(body: suspend () -> T): T {
    val result = CompletableFuture<Result<T>>()
    body.startCoroutine(Continuation(EmptyCoroutineContext) { result.complete(it) })
    return result.get().getOrThrow()
}

/** Waits until [condition] holds, at most five seconds. */
fun eventually(what: String, condition: () -> Boolean) {
    val end = System.nanoTime() + 5_000_000_000
    while (!condition()) {
        check(System.nanoTime() < end, "$what: not within five seconds")
        Thread.sleep(10)
    }
}

/** Runs every check and names all that failed, not only the first. */
fun all(vararg checks: Pair<String, () -> Unit>) {
    val failed = checks.mapNotNull { (name, body) ->
        runCatching(body).exceptionOrNull()?.let { "$name: ${it.message ?: it}" }
    }
    check(failed.isEmpty(), "${failed.size} of ${checks.size} failed\n" + failed.joinToString("\n"))
}

/** Runs [body], whose outcome does not matter. */
fun attempt(body: () -> Unit) {
    try {
        body()
    } catch (_: RuntimeException) {
        // Only what the call did before it failed is looked at.
    }
}
