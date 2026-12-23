package veldtest

import gen.nv.greeter.GreeterClient
import gen.nv.greeter.HelloRequest
import gen.nv.runtime.ClientOptions
import gen.nv.veld.ValidationError

/** `validate = false`: a bad request is sent, until the caller asks for the check. */
object Unvalidated {
    @JvmStatic
    fun main(args: Array<String>) = Stub { _, socket -> socket.reply(200, """{"text":"hi"}""") }.use { stub ->
        equal("hi", GreeterClient(ClientOptions(stub.url)).helloBlocking(HelloRequest("ab")).text, "sent")
        equal("/greeter/hello?name=ab", stub.seen.single().target, "the query")
        val strict = GreeterClient(ClientOptions(stub.url, validate = true))
        thrown<ValidationError>("checked") { strict.helloBlocking(HelloRequest("ab")) }
        equal(1, stub.seen.size, "not sent")
        println("unvalidated ok")
    }
}
