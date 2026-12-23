import Contracts
import Foundation

private func booking(_ guest: String, revision: Int64 = 1) throws -> AppAPI.Booking.Input {
    guard let start = VeldInstant("2026-01-01T00:00:00Z"), let end = VeldInstant("2026-01-03T00:00:00Z"),
        let price = VeldDecimal("120.50")
    else { throw Failure("literals") }
    return .init(guest: guest, start: start, end: end, guests: 2, price: price, revision: revision)
}

/// `app.veld` against its Node server.
func checkPlatform(_ base: String) async throws {
    let client = AppDeskClient(ClientOptions(baseURL: base, bearer: { "good" }))
    try await checkVersions(client)
    try await checkRules(base)
    try await checkLimits(base)
    try await checkDeadlines(client, base)
    try await checkSignIn(base)
    try await checkKinds(client)
    try await checkBrokenAnswers(base)
    try await checkCancellation(client)
    if hasWebSockets { try await checkLongMessages(base) }
}

/// Foundation cuts long messages in pieces outside Apple platforms, and forgets those it has not
/// given out when the socket closes. The transport repairs both.
private func checkLongMessages(_ base: String) async throws {
    guard let url = URL(string: base.replacingOccurrences(of: "http", with: "ws") + "/raw/ws") else {
        throw Failure("a URL")
    }
    let socket = try await URLSessionTransport.shared.connect(VeldRequest(method: "GET", url: url))
    for letter in ["a", "b", "c"] {
        guard case .text(let text) = try await socket.receive() else { throw Failure("message \(letter)") }
        try expect(text == #"{"data":""# + String(repeating: letter, count: 100_000) + #""}"#, "message \(letter)")
    }
    try expectEqual(try await socket.receive(), .closed(code: 1000))
}

private func checkVersions(_ client: AppDeskClient) async throws {
    let first = try await client.book(.init(body: booking("Ada"), idempotencyKey: "k-1"))
    try expectEqual(first.nights, 4)
    // The same key gives the first answer again, and another body with it is refused.
    let again = try await client.book(.init(body: booking("Ada"), idempotencyKey: "k-1"))
    try expectEqual(again, first)
    try await expectError(VeldAPI.Conflict.self, "a key with another request") {
        try await client.book(.init(body: booking("Bob"), idempotencyKey: "k-1"))
    }

    let etag = Box<String?>(nil)
    let seen = try await client.getBooking(
        .init(id: first.id), options: .init(onResponse: { info in etag.set(info.etag) }))
    try expectEqual(etag.get(), "\"1\"")
    let renamed = try await client.rename(.init(id: first.id, body: .init(guest: "Eve"), ifMatch: .init(seen.revision)))
    try expectEqual(renamed.revision, 2)
    let stale = try await expectError(VeldAPI.PreconditionFailed.self, "an old version") {
        try await client.rename(.init(id: first.id, body: .init(guest: "Zoe"), ifMatch: 1))
    }
    try expectEqual(stale.data.expected, 1)
    try expectEqual(stale.data.actual, 2)
    _ = try await client.rename(.init(id: first.id, body: .init(guest: "Zoe"), ifMatch: .any))

    let taken = try await expectError(AppAPI.RoomTaken.self, "a declared error") {
        try await client.book(.init(body: booking("taken"), idempotencyKey: "k-2"))
    }
    try expectEqual(taken.data.until?.text, "2026-01-01T23:00:00.5Z")
    let closed = try await expectError(AppAPI.Closed.self, "an error with a status of the endpoint") {
        try await client.book(.init(body: booking("closed"), idempotencyKey: "k-3"))
    }
    try expectEqual(closed.context.status, 503)
}

private func checkRules(_ base: String) async throws {
    let mismatches = Box<[ContractMismatch]>([])
    let client = AppDeskClient(
        ClientOptions(baseURL: base, bearer: { "good" }, onContractMismatch: { m in mismatches.change { $0.append(m) } }))
    var bad = try booking("Ada")
    bad.end = bad.start
    // Before the first answer the client does not know that the server has the same rules.
    let remote = try await expectError(VeldAPI.ValidationError.self, "the rules of the server") {
        try await client.book(.init(body: bad, idempotencyKey: "r-1"))
    }
    let local = try await expectError(VeldAPI.ValidationError.self, "the rules of the client") {
        try await client.book(.init(body: bad, idempotencyKey: "r-1"))
    }
    try expect(!remote.context.isLocal && local.context.isLocal, "where the rules ran")
    try expectEqual(local.data, remote.data)
    try expectEqual(local.context.violations, remote.context.violations)
    try expectEqual(local.context.violations.map(\.messageKey), ["app/Booking.endAfterStart"])
    try expectEqual(mismatches.get(), [])

    let lax = AppDeskClient(ClientOptions(baseURL: base, bearer: { "good" }, rules: false))
    try await lax.nothing(.init(body: [:]))
    let checked = try await expectError(VeldAPI.ValidationError.self, "rules: false") {
        try await lax.book(.init(body: bad, idempotencyKey: "r-2"))
    }
    try expect(!checked.context.isLocal, "only the server checks the rules")
    // The language of the server's message follows the header.
    let arabic = AppDeskClient(
        ClientOptions(baseURL: base, bearer: { "good" }, headers: { ["accept-language": "pt-BR"] }, rules: false))
    let translated = try await expectError(VeldAPI.ValidationError.self, "a translated message") {
        try await arabic.book(.init(body: bad, idempotencyKey: "r-3"))
    }
    try expectEqual(translated.data.issues.map(\.message), ["A reserva deve terminar depois de começar"])
}

/// The server's clock moves only when the client waits.
private func checkLimits(_ base: String) async throws {
    let hasty = AppDeskClient(ClientOptions(baseURL: base, retryOnLimit: false))
    _ = try await hasty.limited()
    let refused = try await expectError(VeldAPI.TooManyRequests.self, "the limit") { try await hasty.limited() }
    try expect((refused.data.retryAfter ?? 0) >= 1, "when to try again")
    let waits = Box<[TimeInterval]>([])
    // By default the client waits.
    var options = ClientOptions(baseURL: base)
    options.sleep = { seconds in
        waits.change { $0.append(seconds) }
        guard let tick = URL(string: base + "/raw/tick") else { throw Failure("a URL") }
        _ = try await URLSessionTransport.shared.send(VeldRequest(method: "GET", url: tick))
    }
    let patient = AppDeskClient(options)
    try expectEqual(try await patient.limited(), "limited")
    try expectEqual(waits.get(), [1])
    // Not when the wait does not fit in the time of the call, and never for a plain post.
    try await expectError(VeldAPI.TooManyRequests.self, "a wait that is too long") {
        try await patient.limited(options: .init(timeout: 0.5))
    }
    _ = try await patient.counted(.init(body: .init(guest: "a")))
    let before = waits.get().count
    try await expectError(VeldAPI.TooManyRequests.self, "a post") { try await patient.counted(.init(body: .init(guest: "a"))) }
    try expectEqual(waits.get().count, before)
}

private func checkDeadlines(_ client: AppDeskClient, _ base: String) async throws {
    let started = Date()
    // The limit in the contract is 150 ms, and so is the deadline of the server.
    do {
        try await client.slow()
        throw Failure("a slow call ends")
    } catch let error as VeldTransportError {
        try expectEqual(error.message, "GET /desk/slow timed out after 150 ms")
    } catch let error as VeldAPI.DeadlineExceeded {
        try expectEqual(error.data.timeoutMs, 150)
    }
    try expect(Date().timeIntervalSince(started) < 1.2, "it ended in time")
    try await expectError(VeldAPI.DeadlineExceeded.self, "the deadline of the server") {
        try await client.slow(options: .init(timeout: 5))
    }
    let short = AppDeskClient(ClientOptions(baseURL: base, timeout: 0.05))
    let late = try await expectError(VeldTransportError.self, "the limit of the client") { try await short.slow() }
    try expectEqual(late.message, "GET /desk/slow timed out after 50 ms")
}

private func checkSignIn(_ base: String) async throws {
    let basic = AppDeskClient(ClientOptions(baseURL: base, basic: { .init(username: "ada", password: "pä:ss") }))
    try expect(try await basic.whoBasic().contains("ada"), "basic")
    let key = AppDeskClient(ClientOptions(baseURL: base, apiKey: { "k1" }))
    try expect(try await key.whoKey().contains("key"), "an API key")
    try await expectError(VeldAPI.Unauthorized.self, "no API key") { try await basic.whoKey() }
    let split = AppDeskClient(ClientOptions(baseURL: base, apiKey: { "k1\r\nX-Evil: 1" }))
    let refused = try await expectError(VeldTransportError.self, "a header with a line break") { try await split.whoKey() }
    try expect(!refused.message.contains("Evil"), "the value is not repeated")
    struct Expired: Error {}
    let broken = AppDeskClient(ClientOptions(baseURL: base, bearer: { throw Expired() }))
    try await expectError(Expired.self, "the error of the app comes through") {
        try await broken.getBooking(.init(id: UUID()))
    }
}

private func checkKinds(_ client: AppDeskClient) async throws {
    guard let day = VeldDate("2026-02-28"), let amount = VeldDecimal("1.50"), let hour = VeldTime("09:30:00"),
        let moment = VeldInstant("2026-01-01T00:00:00.5+01:00")
    else { throw Failure("literals") }
    let heard = try await call(client, day, amount, moment, hour)
    let expected: Json = [
        "day": "2026-02-28", "text": "a/b c?ü%", "amount": "1.50", "big": "9007199254740993",
        "moment": "2025-12-31T23:00:00.5Z", "hour": "09:30:00", "ratio": 1.5, "flag": false, "state": "paid",
        "words": ["x&y", "", "z"], "trace": "t 1",
    ]
    try expectEqual(heard, expected)
    try expectEqual(try await client.blob(), Data([0, 1, 254, 255]))
}

/// `kinds` is deprecated: only a deprecated function may call it without a warning.
@available(*, deprecated)
private func deprecatedCall(
    _ client: AppDeskClient, _ day: VeldDate, _ amount: VeldDecimal, _ moment: VeldInstant, _ hour: VeldTime
) async throws -> Json {
    try await client.kinds(
        .init(
            day: day, text: "a/b c?ü%", amount: amount, big: 9_007_199_254_740_993, moment: moment, hour: hour,
            ratio: 1.5, flag: false, state: .paid, words: ["x&y", "", "z"], trace: "t 1"))
}

private protocol Kinds {
    func kinds(_ client: AppDeskClient, _ day: VeldDate, _ amount: VeldDecimal, _ moment: VeldInstant, _ hour: VeldTime)
        async throws -> Json
}

private struct DeprecatedKinds: Kinds {
    @available(*, deprecated)
    func kinds(
        _ client: AppDeskClient, _ day: VeldDate, _ amount: VeldDecimal, _ moment: VeldInstant, _ hour: VeldTime
    ) async throws -> Json {
        try await deprecatedCall(client, day, amount, moment, hour)
    }
}

private func call(
    _ client: AppDeskClient, _ day: VeldDate, _ amount: VeldDecimal, _ moment: VeldInstant, _ hour: VeldTime
) async throws -> Json {
    let kinds: any Kinds = DeprecatedKinds()
    return try await kinds.kinds(client, day, amount, moment, hour)
}

private func checkBrokenAnswers(_ base: String) async throws {
    func message(_ path: String) async throws -> String {
        let client = AppDeskClient(ClientOptions(baseURL: base + "/raw/" + path + "?x=", bearer: { "good" }))
        return try await expectError(VeldTransportError.self, path) { try await client.getBooking(.init(id: UUID())) }.message
    }
    try expectEqual(try await message("text"), "GET /desk/{id}: response body is not valid JSON (HTTP 200)")
    try expectEqual(try await message("empty"), "GET /desk/{id}: empty response body")
    let shape = try await message("shape")
    try expect(shape.contains("`id`") && !shape.contains("secret-value"), shape)
    try expectEqual(try await message("drop"), "GET /desk/{id} failed")
    let cut = try await message("cut")
    try expect(cut == "GET /desk/{id}: could not read the response" || cut == "GET /desk/{id} failed", cut)
    let proxy = AppDeskClient(ClientOptions(baseURL: base + "/raw/html?x=", bearer: { "good" }))
    let page = try await expectError(VeldHttpError.self, "the page of a proxy") {
        try await proxy.getBooking(.init(id: UUID()))
    }
    try expectEqual(page.status, 502)
    try expectEqual(page.body, "<h1>Bad gateway</h1>")
}

private func checkCancellation(_ client: AppDeskClient) async throws {
    let task = Task { try await client.slow(options: .init(timeout: 30)) }
    try await Task.sleep(nanoseconds: 50_000_000)
    task.cancel()
    try await expectError(CancellationError.self, "a cancelled call") { try await task.value }
}

/// A value that a callback and the check share.
final class Box<Value: Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private var value: Value

    init(_ value: Value) { self.value = value }
    func get() -> Value { lock.withLock { value } }
    func set(_ value: Value) { lock.withLock { self.value = value } }
    func change(_ body: (inout Value) -> Void) { lock.withLock { body(&value) } }
}
