package veldtest

import gen.readonly_nested.readonly_nested.Basket
import gen.readonly_nested.readonly_nested.BasketsClient
import gen.readonly_nested.readonly_nested.Extra
import gen.readonly_nested.readonly_nested.Filter
import gen.readonly_nested.readonly_nested.FindRequest
import gen.readonly_nested.readonly_nested.Full
import gen.readonly_nested.readonly_nested.Gift
import gen.readonly_nested.readonly_nested.Row
import gen.readonly_nested.readonly_nested.SaveExtraRequest
import gen.readonly_nested.readonly_nested.SaveNamedRequest
import gen.readonly_nested.readonly_nested.SaveRequest
import gen.readonly_nested.readonly_nested.SaveRowsRequest
import gen.readonly_nested.readonly_nested.Size
import gen.readonly_nested.readonly_nested.Stamp
import gen.readonly_nested.runtime.ClientOptions
import gen.readonly_nested.runtime.SocketConnection
import gen.readonly_nested.runtime.SocketListener
import gen.readonly_nested.runtime.Transport
import gen.readonly_nested.runtime.TransportRequest
import gen.readonly_nested.runtime.TransportResponse
import gen.readonly_nested.runtime.VeldTransportError
import gen.readonly_nested.runtime.WebSocketTransport
import java.util.UUID
import java.util.concurrent.CopyOnWriteArrayList

/** What only the server sets, and defaults, at every depth of a request and of an answer. */
object Nested {
    private val id = UUID.fromString("00000000-0000-4000-8000-00000000dead")
    private const val SECRET = "server-only"

    /** Every field a client must not send has a value, as it has when a value the server gave is sent back. */
    private val row = Row(id, price = 5, qty = 2, size = Size.LARGE, stamp = Stamp(SECRET, "n"), total = 987)
    private val gift = Extra.Gift(Gift(SECRET, "ada", true))
    private const val ROW = """{"price":5,"qty":2,"size":"LARGE","stamp":{"note":"n"}}"""
    private const val GIFT = """{"kind":"gift","to":"ada","wrap":true}"""
    private const val ROW_ARM = """{"kind":"row","price":5,"qty":2,"size":"LARGE","stamp":{"note":"n"}}"""

    private fun basket(inside: Basket?) = Basket(
        id, id, "t", Stamp(SECRET, "s"), listOf(row), mapOf("a" to row), listOf(gift, Extra.Row(row)), inside, 987,
    )

    private fun basketText(inside: String) = """{"extras":[$GIFT,$ROW_ARM],$inside"named":{"a":$ROW},""" +
        """"rows":[$ROW],"stamp":{"note":"s"},"title":"t"}"""

    /** Keeps the requests and the socket messages, and answers with [answer]. */
    private class Fake(val status: Int = 200, val answer: String = "null") : Transport, WebSocketTransport {
        val bodies = CopyOnWriteArrayList<String>()
        val urls = CopyOnWriteArrayList<String>()

        override fun execute(request: TransportRequest): TransportResponse {
            bodies.add(request.body?.toString(Charsets.UTF_8).orEmpty())
            urls.add(request.url)
            return TransportResponse(status, emptyMap(), answer.byteInputStream())
        }

        override fun connect(url: String, listener: SocketListener): SocketConnection {
            val connection = object : SocketConnection {
                override fun send(text: String): Boolean = bodies.add(text)

                override fun close(code: Int, reason: String) = Unit
            }
            Thread { Thread.sleep(50); listener.onOpen() }.start()
            return connection
        }
    }

    private fun client(fake: Fake) = BasketsClient(ClientOptions("http://x", bearer = { "t" }, transport = fake))

    /** What [call] sends; the answer does not matter here. */
    private fun sent(call: (BasketsClient) -> Unit): String {
        val fake = Fake()
        attempt { call(client(fake)) }
        return fake.bodies.single()
    }

    @JvmStatic
    fun main(args: Array<String>) {
        all(
            "a model with every shape" to {
                val inner = basketText("")
                equal(basketText(""""inside":$inner,"""), sent { it.saveBlocking(SaveRequest(basket(basket(null)))) }, "body")
            },
            "a list" to { equal("[$ROW]", sent { it.saveRowsBlocking(SaveRowsRequest(listOf(row))) }, "body") },
            "a map" to {
                val named = mapOf("g" to gift, "r" to Extra.Row(row))
                equal("""{"g":$GIFT,"r":$ROW_ARM}""", sent { it.saveNamedBlocking(SaveNamedRequest(named)) }, "body")
            },
            "a union" to { equal(GIFT, sent { it.saveExtraBlocking(SaveExtraRequest(gift)) }, "body") },
            "a query object" to {
                val fake = Fake()
                attempt { client(fake).findBlocking(FindRequest(Filter(SECRET, "a", Size.LARGE))) }
                equal("http://x/baskets/find?size=LARGE&text=a", fake.urls.single(), "url")
            },
            "a WebSocket message" to {
                val fake = Fake()
                client(fake).talk().use { talk ->
                    talk.send(gift)
                    talk.send(Extra.Row(row))
                    eventually("both messages") { fake.bodies.size == 2 }
                }
                equal(listOf(GIFT, ROW_ARM), fake.bodies.toList(), "messages")
            },
            "defaults are sent" to {
                val text = """{"extras":[{"kind":"gift","to":"a","wrap":false}],"named":{},""" +
                    """"rows":[{"price":1,"qty":1,"size":"small"}],"stamp":{"note":"none"},"title":"basket"}"""
                val plain = Basket(stamp = Stamp(), rows = listOf(Row(price = 1)), named = emptyMap(), extras = listOf(Extra.Gift(Gift(to = "a"))))
                equal(text, sent { it.saveBlocking(SaveRequest(plain)) }, "body")
            },
            "missing fields of an answer get their defaults" to ::defaults,
            "an error too" to {
                val data = """{"row":{"id":"$id","price":1,"total":1}}"""
                val problem = """{"type":"${Full.sig}","title":"Full","status":409,"operation":null,"data":$data}"""
                val e = thrown<Full>("full") { client(Fake(409, problem)).saveBlocking(SaveRequest(basket(null))) }
                equal(10 to 1, e.data.limit to e.data.row.qty, "defaults")
            },
            "null is not a missing field" to ::nulls,
        )
        println("nested ok")
    }

    private fun answer(text: String) = client(Fake(200, text)).saveRowsBlocking(SaveRowsRequest(emptyList())).single()

    private fun defaults() {
        val row = """{"id":"$id","price":1,"total":1}"""
        val got = answer("[$row]")
        equal(Row(id, 1, 1, Size.SMALL, null, 1), got, "a row")
        val whole = """{"id":"$id","owner":"$id","stamp":{"by":"a"},"rows":[$row],"named":{"k":$row},""" +
            """"extras":[{"kind":"gift","code":"c","to":"a"},{"kind":"row","id":"$id","price":1,"total":1}],"sum":1}"""
        val basket = client(Fake(200, whole)).saveBlocking(SaveRequest(basket(null)))
        val extras = listOf(Extra.Gift(Gift("c", "a", false)), Extra.Row(got))
        equal(Basket(id, id, "basket", Stamp("a", "none"), listOf(got), mapOf("k" to got), extras, null, 1), basket, "a basket")
    }

    /** `spec/language.md` 5.3: an absent field is absent; `null` is a value, which only `json` has. */
    private fun nulls() {
        for (field in listOf("qty", "size", "stamp")) {
            thrown<VeldTransportError>("`$field` is null") {
                answer("""[{"id":"$id","price":1,"total":1,"$field":null}]""")
            }
        }
    }
}
