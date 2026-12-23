import Foundation
import Orders

/// The calls every client makes against `serve.ts`.
func checkOrders(_ base: String) async throws {
    let userId = UUID(uuidString: "11111111-1111-4111-8111-111111111111")!
    let client = OrdersClient(ClientOptions(baseURL: base + "/", bearer: { "good" }))
    try await client.health()

    let body = OrdersAPI.CreateOrder(
        customerId: userId, items: [.init(sku: "ABC-1", quantity: 2)], payment: .card(.init(last4: "4242")))
    let created = try await client.createOrder(.init(body: body, idempotencyKey: "key-1"))
    try expectEqual(created.status, .pending)
    try expectEqual(created.note, "key-1")
    try expectEqual(created.customer.displayName, "Ada")
    try expectEqual(created.seq, 9_007_199_254_740_993)
    try expectEqual(created.createdAt.text, "2024-05-01T10:00:00Z")
    try expectEqual(created.total.amount.text, "10.50")
    let read = try await client.getOrder(.init(id: created.id))
    try expect(same(read, created), "the order that was read is the one that was created")
    try expectEqual(read, created)

    try await checkOrderErrors(client, body)

    let page = try await client.listOrders(.init(query: .init(status: .pending, tag: ["a", "b c"], limit: 10)))
    try expectEqual(page.items.count, 1)
    try expectEqual(page.total, 1)
    let found = try await client.searchOrders(.init(q: "key-1"))
    try expectEqual(found.map(\.id), [created.id])
    let paid = try await client.payOrder(.init(id: created.id, body: .bank(.init(iban: "DE00"))))
    try expectEqual(paid.status, .paid)
    try expectEqual(paid.payment, .bank(.init(iban: "DE00")))
    try await client.cancelOrder(.init(id: created.id))
    let gone = try await expectError(VeldAPI.NotFound.self, "a cancelled order") {
        try await client.cancelOrder(.init(id: created.id))
    }
    try expect(gone.context.op?.hasPrefix("veld:orders/Orders.cancelOrder@") == true, "the operation")
    try await checkFailures(client, base, body)
}

private func checkOrderErrors(_ client: OrdersClient, _ body: OrdersAPI.CreateOrder) async throws {
    let missing = try await expectError(VeldAPI.NotFound.self, "an unknown order") {
        try await client.getOrder(.init(id: UUID()))
    }
    try expectEqual(missing.context.status, 404)
    try expectEqual(missing.data.resource, "order")
    try expect(VeldAPI.NotFound.matches(missing), "an error has its own signature")
    try expect(!OrdersAPI.OutOfStock.matches(missing), "and not another one")

    var out = body
    out.items[0].sku = "OUT-1"
    let sold = try await expectError(OrdersAPI.OutOfStock.self, "a declared error") {
        try await client.createOrder(.init(body: out))
    }
    try expectEqual(sold.data, .init(sku: "OUT-1"))
    let quota = try await expectError(OrdersAPI.QuotaExceeded.self, "a status of the endpoint") {
        try await client.createOrder(.init(body: body, idempotencyKey: "quota"))
    }
    try expectEqual(quota.context.status, 429)
}

private func checkFailures(_ client: OrdersClient, _ base: String, _ body: OrdersAPI.CreateOrder) async throws {
    // An invalid request never leaves the client, and the server finds the same issues.
    var bad = body
    bad.items[0].sku = "nope"
    bad.items[0].quantity = 0
    let local = try await expectError(VeldAPI.ValidationError.self, "the local check") {
        try await client.createOrder(.init(body: bad))
    }
    let lax = OrdersClient(ClientOptions(baseURL: base, bearer: { "good" }, validate: false))
    let remote = try await expectError(VeldAPI.ValidationError.self, "the check of the server") {
        try await lax.createOrder(.init(body: bad))
    }
    try expect(local.context.isLocal && !remote.context.isLocal, "where the check ran")
    try expectEqual(local.data, remote.data)
    try expectEqual(local.context.op, remote.context.op)
    try expectEqual(local.data.issues.map(\.path), ["body.items[0].sku", "body.items[0].quantity"])

    let stranger = OrdersClient(ClientOptions(baseURL: base, bearer: { "bad" }))
    try await expectError(VeldAPI.Unauthorized.self, "a wrong token") { try await stranger.listOrders(.init(query: .init())) }
    let anonymous = OrdersClient(ClientOptions(baseURL: base))
    try await expectError(VeldAPI.Unauthorized.self, "no token") { try await anonymous.listOrders(.init(query: .init())) }
    let boom = try await expectError(VeldAPI.Internal.self, "a crash of the server") { try await client.boom() }
    try expect(!boom.json().canonicalText.contains("secret"), "nothing leaks")

    try await checkNoServer()
}

/// FoundationNetworking on Windows does not hear that a connection was refused: the call ends with
/// its time limit there.
private func checkNoServer() async throws {
    let nowhere = OrdersClient(ClientOptions(baseURL: "http://127.0.0.1:9", bearer: { "good" }, timeout: 4))
    let failed = try await expectError(VeldTransportError.self, "no server") {
        try await nowhere.getOrder(.init(id: UUID()))
    }
    #if os(Windows)
        try expectEqual(failed.message, "GET /orders/{id} timed out after 4000 ms")
    #else
        try expectEqual(failed.message, "GET /orders/{id} failed")
        try expect(failed.cause != nil, "the error of the platform")
    #endif
}
