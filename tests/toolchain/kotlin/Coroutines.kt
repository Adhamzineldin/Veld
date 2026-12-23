package veldtest

import gen.probe.probe.Busy
import gen.probe.probe.ProbeClient
import gen.probe.probe.ReadRequest
import gen.probe.runtime.CallOptions
import gen.probe.runtime.ClientOptions
import gen.probe.runtime.VeldTransportError
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import readme.probe.example1.cancellable

/** The function the README gives to an app with `kotlinx.coroutines`, taken from the README itself. */
object Coroutines {
    private const val ITEM = """{"id":"a","n":1}"""

    @JvmStatic
    fun main(args: Array<String>) {
        answers()
        cancelled()
        println("coroutines ok")
    }

    private fun answers() = Stub { seen, socket ->
        val busy = """{"type":"${Busy.sig}","title":"Busy","status":409,"operation":null,"data":{"why":"x"}}"""
        if (seen.target.endsWith("busy")) socket.reply(409, busy) else socket.reply(200, ITEM)
    }.use { stub ->
        val client = ProbeClient(ClientOptions(stub.url, bearer = { "t" }))
        runBlocking {
            equal(1, cancellable { client.read(ReadRequest("a"), CallOptions(cancel = it)) }.n, "an answer passes")
            val e = runCatching { cancellable { client.read(ReadRequest("busy"), CallOptions(cancel = it)) } }.exceptionOrNull()
            check(e is Busy, "a typed error passes: $e")
        }
        val nowhere = ProbeClient(ClientOptions("http://127.0.0.1:1", bearer = { "t" }))
        thrown<VeldTransportError>("a failure passes") {
            runBlocking { cancellable { nowhere.read(ReadRequest("a"), CallOptions(cancel = it)) } }
        }
    }

    /** The coroutine ends at once and as cancelled, though the server never answers. */
    private fun cancelled() = Stub { _, _ -> Thread.sleep(5_000) }.use { stub ->
        val client = ProbeClient(ClientOptions(stub.url, bearer = { "t" }))
        val outcome = AtomicReference<Throwable>()
        runBlocking {
            val job = launch(Dispatchers.Default) {
                try {
                    val item = cancellable { client.read(ReadRequest("a"), CallOptions(cancel = it)) }
                    println(item)
                } catch (e: Throwable) {
                    outcome.set(e)
                    throw e
                }
            }
            while (stub.seen.isEmpty()) delay(10)
            val start = System.nanoTime()
            job.cancelAndJoin()
            check(System.nanoTime() - start < 2_000_000_000, "cancelling does not wait for the server")
            check(outcome.get() is CancellationException, "it ends as cancelled: ${outcome.get()}")
        }
    }
}
