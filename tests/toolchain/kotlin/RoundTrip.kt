package veldtest

import gen.ca.orders.BankTransfer
import gen.ca.orders.CancelOrderRequest
import gen.ca.orders.Card
import gen.ca.orders.CreateOrder
import gen.ca.orders.CreateOrderRequest
import gen.ca.orders.GetOrderRequest
import gen.ca.orders.ListOrdersRequest
import gen.ca.orders.Order
import gen.ca.orders.OrderFilter
import gen.ca.orders.OrderItem
import gen.ca.orders.OrdersClient
import gen.ca.orders.OutOfStock
import gen.ca.orders.PayOrderRequest
import gen.ca.orders.Payment
import gen.ca.orders.QuotaExceeded
import gen.ca.orders.SearchOrdersRequest
import gen.ca.orders.Status
import gen.ca.runtime.ClientOptions
import gen.ca.runtime.ResponseInfo
import gen.ca.runtime.CallOptions
import gen.ca.runtime.VeldHttpError
import gen.ca.veld.Internal
import gen.ca.veld.NotFound
import gen.ca.veld.Unauthorized
import gen.ca.veld.ValidationError
import java.math.BigDecimal
import java.time.Instant
import java.util.UUID

/** The realistic contract against the generated Node server; the scenario of `ts/roundtrip.ts`. */
object RoundTrip {
    private val customer = UUID.fromString("11111111-1111-4111-8111-111111111111")

    @JvmStatic
    fun main(args: Array<String>) {
        val url = args[0]
        val client = OrdersClient(ClientOptions(url, bearer = { "good" }))
        val lax = OrdersClient(ClientOptions(url, bearer = { "good" }, validate = false))
        await { calls(client) }
        blocking(client)
        await { errors(client) }
        await { validation(client, lax) }
        await { auth(url) }
        println("round trip ok")
    }

    private fun order(sku: String = "ABC-1", quantity: Int = 2, payment: Payment? = null) =
        CreateOrder(customerId = customer, items = listOf(OrderItem(sku, quantity)), payment = payment)

    private suspend fun calls(client: OrdersClient) {
        client.health()
        val card = Payment.Card(Card("4242"))
        var seen: ResponseInfo? = null
        val created = client.createOrder(
            CreateOrderRequest(order(payment = card), idempotencyKey = "key-1"),
            CallOptions(onResponse = { seen = it }),
        )
        equal(201, seen?.status, "the status of the answer")
        equal(Status.PENDING, created.status, "a default")
        equal("key-1", created.note, "the header parameter arrives")
        equal("Ada", created.customer.displayName, "a renamed member")
        equal(card, created.payment, "a union")
        equal(9007199254740993L, created.seq, "a long is exact")
        equal(Instant.parse("2024-05-01T10:00:00Z"), created.createdAt, "an offset")
        equal(BigDecimal("10.50"), created.total.amount, "a decimal keeps its text")
        equal(created, client.getOrder(GetOrderRequest(created.id)), "read back")

        val page = client.listOrders(
            ListOrdersRequest(OrderFilter(status = Status.PENDING, tag = listOf("a", "b c"), limit = 10)),
        )
        equal(1L, page.total, "the total of a page")
        equal(listOf(created), page.items, "the items of a page")
        equal(1, page.size, "the size of a page")
        equal(emptyList<Order>(), client.listOrders(ListOrdersRequest(OrderFilter(status = Status.PAID))).items, "none paid")

        equal(listOf(created), client.searchOrders(SearchOrdersRequest("key-1")), "found")
        equal(emptyList<Order>(), client.searchOrders(SearchOrdersRequest("a b&c=d/é😀", limit = 3)), "an escaped query")

        val bank = Payment.BankTransfer(BankTransfer("DE00"))
        val paid = client.payOrder(PayOrderRequest(created.id, bank))
        equal(Status.PAID, paid.status, "paid")
        equal(bank, paid.payment, "the union of the answer")

        client.cancelOrder(CancelOrderRequest(created.id))
        val gone = thrown<NotFound>("cancelled twice") { client.cancelOrder(CancelOrderRequest(created.id)) }
        check(NotFound.matches(gone, OrdersClient), "raised by the service")
    }

    private fun blocking(client: OrdersClient) {
        val created = client.createOrderBlocking(CreateOrderRequest(order()))
        equal(created, client.getOrderBlocking(GetOrderRequest(created.id)), "blocking")
        client.cancelOrderBlocking(CancelOrderRequest(created.id))
        thrown<NotFound>("blocking error") { client.getOrderBlocking(GetOrderRequest(created.id)) }
    }

    private suspend fun errors(client: OrdersClient) {
        val missing = thrown<NotFound>("getOrder") { client.getOrder(GetOrderRequest(UUID.randomUUID())) }
        equal(404, missing.status, "status")
        equal("order", missing.data.resource, "data")
        check(missing.op.orEmpty().startsWith("veld:orders/Orders.getOrder@"), "op ${missing.op}")
        check(!missing.isLocal, "the server raised it")

        val stock = thrown<OutOfStock>("createOrder") { client.createOrder(CreateOrderRequest(order("OUT-1"))) }
        equal(409, stock.status, "status")
        equal("OUT-1", stock.data.sku, "data")

        val quota = thrown<QuotaExceeded>("the status of the use site") {
            client.createOrder(CreateOrderRequest(order(), idempotencyKey = "quota"))
        }
        equal(429, quota.status, "status")
        equal(5, quota.data.limit, "data")

        val boom = thrown<Internal>("an undeclared failure") { client.boom() }
        equal(500, boom.status, "status")
        check(!boom.veldCanonical().contains("secret") && !boom.toString().contains("secret"), "nothing leaks")
    }

    private suspend fun validation(client: OrdersClient, lax: OrdersClient) {
        val bad = CreateOrderRequest(CreateOrder(customerId = customer, items = emptyList(), note = "x".repeat(501)))
        val local = thrown<ValidationError>("local") { client.createOrder(bad) }
        val remote = thrown<ValidationError>("remote") { lax.createOrder(bad) }
        check(local.isLocal && !remote.isLocal, "who raised it")
        equal(remote.data, local.data, "the same issues, with the same texts")
        equal(remote, local, "the same error")
        equal(listOf("body.items", "body.note"), local.data.issues.map { it.path }, "paths")

        val item = CreateOrderRequest(order("bad sku", 0))
        val one = thrown<ValidationError>("local") { client.createOrder(item) }
        equal(thrown<ValidationError>("remote") { lax.createOrder(item) }, one, "inside a list")
        val query = ListOrdersRequest(OrderFilter(limit = 0))
        equal(
            thrown<ValidationError>("remote") { lax.listOrders(query) },
            thrown<ValidationError>("local") { client.listOrders(query) },
            "a query object",
        )
    }

    private suspend fun auth(url: String) {
        val id = GetOrderRequest(UUID.randomUUID())
        thrown<Unauthorized>("a wrong token") { OrdersClient(ClientOptions(url, bearer = { "bad" })).getOrder(id) }
        thrown<Unauthorized>("no token") { OrdersClient(ClientOptions(url)).getOrder(id) }
        val body = CreateOrderRequest(order())
        thrown<Unauthorized>("a wrong token with a body") { OrdersClient(ClientOptions(url, bearer = { "bad" })).createOrder(body) }
        val elsewhere = OrdersClient(ClientOptions("$url/nowhere/", bearer = { "good" }))
        equal(404, thrown<VeldHttpError>("no such route") { elsewhere.getOrder(id) }.status, "status")
    }
}
