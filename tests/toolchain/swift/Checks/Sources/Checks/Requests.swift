import Contracts
import Foundation

/// Answers every request itself and keeps what it saw.
private final class FakeTransport: VeldTransport {
    let requests = Box<[VeldRequest]>([])
    private let answer: @Sendable (Int) -> VeldResponse

    init(_ answer: @escaping @Sendable (Int) -> VeldResponse) { self.answer = answer }

    func send(_ request: VeldRequest) async throws -> VeldResponse {
        requests.change { $0.append(request) }
        return answer(requests.get().count)
    }

    func connect(_ request: VeldRequest) async throws -> any VeldSocket {
        requests.change { $0.append(request) }
        throw Failure("no network")
    }
}

private func json(_ text: String) -> VeldResponse { VeldResponse(status: 200, body: Data(text.utf8)) }

/// What leaves the client, and what it makes of answers that a server cannot be asked for.
func checkRequests() async throws {
    let transport = FakeTransport { _ in VeldResponse(status: 204) }
    let client = AppDeskClient(
        ClientOptions(
            baseURL: "https://api.example.com/v1//", bearer: { "t" },
            headers: { ["AUTHORIZATION": "mine", "X-App": "1", "accept": "text/x"] }, transport: transport))
    try await client.nothing(.init(body: ["b": [], "a": []]))
    guard let sent = transport.requests.get().first else { throw Failure("a request") }
    try expectEqual(sent.url.absoluteString, "https://api.example.com/v1/desk/none")
    try expectEqual(sent.method, "POST")
    try expectEqual(sent.body, Data(#"{"a":[],"b":[]}"#.utf8))
    try expectEqual(sent.headers, ["AUTHORIZATION": "mine", "X-App": "1", "accept": "text/x", "Content-Type": "application/json"])

    // The credentials of the client win over a header of the app.
    _ = try? await client.getBooking(.init(id: UUID()))
    try expectEqual(transport.requests.get().last?.headers["Authorization"], "Bearer t")
    try expect(transport.requests.get().last?.headers["AUTHORIZATION"] == nil, "one header of a name")

    for bad in ["", "api.example.com", "ftp://x", "http://"] {
        let wrong = AppDeskClient(ClientOptions(baseURL: bad, transport: transport))
        try await expectError(VeldTransportError.self, "the base URL `\(bad)`") { try await wrong.slow() }
    }
    try await checkDigest()
    try await checkRetries()
    try await checkPieces()
    try await checkSocketRequest()
}

/// Rules stop a request only while the last answer came from a server with the same rules.
private func checkDigest() async throws {
    let digest = Box<String?>("other")
    let transport = FakeTransport { _ in
        VeldResponse(status: 204, headers: digest.get().map { ["veld-rules": $0] } ?? [:])
    }
    let mismatches = Box<[ContractMismatch]>([])
    let client = AppDeskClient(
        ClientOptions(
            baseURL: "http://x", bearer: { "t" }, onContractMismatch: { m in mismatches.change { $0.append(m) } },
            transport: transport))
    let start = VeldInstant.now()
    guard let price = VeldDecimal("1") else { throw Failure("a literal") }
    let bad = AppAPI.Booking.Input(guest: "a", start: start, end: start, guests: 1, price: price, revision: 1)
    try await client.slow()
    try await client.slow()
    guard let mismatch = mismatches.get().first else { throw Failure("a mismatch") }
    try expectEqual(mismatches.get().count, 1)
    try expectEqual(mismatch.serverDigest, "other")
    try expectEqual(mismatch.service, "Desk")
    // Another contract: the request goes out, and the empty answer is the error.
    try await expectError(VeldTransportError.self, "the server decides") {
        try await client.book(.init(body: bad, idempotencyKey: "k"))
    }
    digest.set(mismatch.clientDigest)
    try await client.slow()
    let count = transport.requests.get().count
    try await expectError(VeldAPI.ValidationError.self, "the same contract") {
        try await client.book(.init(body: bad, idempotencyKey: "k"))
    }
    try expectEqual(transport.requests.get().count, count)
}

/// A refused `@idempotent` call is sent once more with the same key, and only once.
private func checkRetries() async throws {
    func attempts(_ data: String, refusals: Int, retryOnLimit: Bool? = nil) async throws -> (keys: [String?], waits: [TimeInterval], isRefused: Bool) {
        let refusal = #"{"type":"\#(VeldAPI.TooManyRequests.sig)","title":"TooManyRequests","status":429,"data":\#(data)}"#
        let room = #"{"id":"00000000-0000-4000-8000-000000000001","name":"a"}"#
        let transport = FakeTransport { attempt in
            attempt <= refusals
                ? VeldResponse(status: 429, body: Data(refusal.utf8)) : VeldResponse(status: 201, body: Data(room.utf8))
        }
        let waits = Box<[TimeInterval]>([])
        var options = ClientOptions(baseURL: "http://x", bearer: { "t" }, transport: transport)
        if let retryOnLimit { options.retryOnLimit = retryOnLimit }
        options.sleep = { seconds in waits.change { $0.append(seconds) } }
        let client = LimitsRoomsClient(options)
        var isRefused = false
        do {
            _ = try await client.create(.init(body: try .decode(text: room), idempotencyKey: "k-1"))
        } catch is VeldAPI.TooManyRequests {
            isRefused = true
        }
        return (transport.requests.get().map { $0.headers["Idempotency-Key"] }, waits.get(), isRefused)
    }
    let waited = try await attempts(#"{"retryAfter":7}"#, refusals: 1)
    try expectEqual(waited.keys, ["k-1", "k-1"])
    try expectEqual(waited.waits, [7])
    try expect(!waited.isRefused, "the second answer counts")
    let twice = try await attempts(#"{"retryAfter":7}"#, refusals: 2)
    try expect(twice.isRefused && twice.keys.count == 2, "only once")
    let off = try await attempts(#"{"retryAfter":7}"#, refusals: 1, retryOnLimit: false)
    try expect(off.isRefused && off.keys.count == 1 && off.waits.isEmpty, "retryOnLimit: false")
    let unknown = try await attempts("{}", refusals: 1)
    try expect(unknown.isRefused && unknown.keys.count == 1, "no time to wait for")
    // The default limit of a call is 60 seconds.
    let long = try await attempts(#"{"retryAfter":61}"#, refusals: 1)
    try expect(long.isRefused && long.waits.isEmpty, "a wait that does not fit")
}

/// An event stream cut at every place, with every line ending, a mark at the start and comments.
private func checkPieces() async throws {
    let events = "\u{FEFF}: hi\r\nid: 1\r\ndata: {\"n\":1,\"label\":\"ü😀\",\r\ndata: \"when\":\"2026-01-01T00:00:00Z\"}\r\n\r\n"
        + "event: tick\rdata:{\"n\":2,\"label\":\"b\",\"when\":\"2026-01-01T00:00:00Z\"}\r\rid: 9\n\ndata: {\"cut\""
    let bytes = Array(events.utf8)
    for size in [1, 2, 3, 7, bytes.count] {
        let transport = FakeTransport { _ in
            let (body, sink) = AsyncThrowingStream<Data, any Error>.makeStream()
            for start in stride(from: 0, to: bytes.count, by: size) {
                sink.yield(Data(bytes[start..<min(start + size, bytes.count)]))
            }
            sink.finish()
            return VeldResponse(info: .init(status: 200), body: body)
        }
        let client = StreamingLiveClient(ClientOptions(baseURL: "http://x", transport: transport))
        var labels: [String] = []
        for try await tick in client.forever() { labels.append(tick.label) }
        try expectEqual(labels, ["ü😀", "b"], "pieces of \(size)")
        try expectEqual(transport.requests.get().first?.headers["Accept"], "text/event-stream")
    }
}

private func checkSocketRequest() async throws {
    let transport = FakeTransport { _ in json("{}") }
    let client = VaultClient(ClientOptions(baseURL: "https://x/", bearer: { "a b" }, transport: transport))
    let failed = try await expectError(VeldTransportError.self, "no connection") {
        for try await _ in try client.echo().messages {}
    }
    try expectEqual(failed.message, "WS /vault/echo: could not connect")
    try expectEqual(transport.requests.get().first?.url.absoluteString, "wss://x/vault/echo?access_token=a%20b")
}
