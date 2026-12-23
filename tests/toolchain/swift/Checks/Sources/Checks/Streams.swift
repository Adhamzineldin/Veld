import Contracts
import Foundation

/// `streaming/live.veld` against `stream_server.ts`.
func checkStreams(_ base: String) async throws {
    let client = StreamingLiveClient(ClientOptions(baseURL: base))
    var numbers: [Int32] = []
    for try await tick in client.ticks(.init(count: 3)) {
        numbers.append(tick.n)
        try expectEqual(tick.label, "tick \(tick.n)")
    }
    try expectEqual(numbers, [0, 1, 2])

    // A failure before the first event, and one in the middle.
    let early = try await expectError(StreamingAPI.QuotaExceeded.self, "before the first event") {
        for try await _ in client.ticks(.init(count: -1)) {}
    }
    try expectEqual(early.context.status, 429)
    let count = Box(0)
    let late = try await expectError(StreamingAPI.QuotaExceeded.self, "in the middle") {
        for try await _ in client.ticks(.init(count: 5, failAt: 2)) { count.change { $0 += 1 } }
    }
    try expectEqual(late.data.limit, 2)
    try expectEqual(count.get(), 2)
    try expect(late.context.op?.hasPrefix("veld:streaming/Live.ticks@") == true, "the operation")

    let ids = Box<[String]>([])
    let options = StreamOptions(lastEventId: "4", onEventId: { id in ids.change { $0.append(id) } })
    var resumed: [Int32] = []
    for try await tick in client.roomEvents(.init(room: "a b"), options: options) { resumed.append(tick.n) }
    try expectEqual(resumed, [5, 6, 7])
    try expectEqual(ids.get(), ["5", "6", "7"])
    try await expectError(StreamingAPI.NoSuchRoom.self, "a declared error") {
        for try await _ in client.roomEvents(.init(room: "nope")) {}
    }
    let shape = try await expectError(VeldTransportError.self, "an event that does not fit") {
        for try await _ in client.roomEvents(.init(room: "bad")) {}
    }
    try expect(shape.message.contains("`n`"), shape.message)

    try await checkStreamEnds(client)

    let vault = VaultClient(ClientOptions(baseURL: base, bearer: { "good" }))
    var heard = 0
    for try await _ in vault.feed() { heard += 1 }
    try expectEqual(heard, 2)
    let stranger = VaultClient(ClientOptions(baseURL: base))
    try await expectError(VeldAPI.Unauthorized.self, "no token") { for try await _ in stranger.feed() {} }
}

/// Leaving the loop and cancelling the task both end the stream without an error.
private func checkStreamEnds(_ client: StreamingLiveClient) async throws {
    var seen = 0
    let started = Date()
    for try await _ in client.forever() {
        seen += 1
        if seen == 3 { break }
    }
    try expectEqual(seen, 3)
    // The events arrive while the stream runs: a buffered body would never end.
    try expect(Date().timeIntervalSince(started) < 5, "the events come one by one")
    let task = Task {
        var count = 0
        for try await _ in client.forever() { count += 1 }
        return count
    }
    try await Task.sleep(nanoseconds: 400_000_000)
    task.cancel()
    try expect(try await task.value > 0, "a cancelled stream ends quietly")
}

/// The same contract over WebSockets.
func checkSockets(_ base: String) async throws {
    let client = StreamingLiveClient(ClientOptions(baseURL: base))
    guard hasWebSockets else { return try await checkNoSockets(client) }
    let chat = try client.chat(.init(room: "a b", nick: "Ada & Ü"))
    try await chat.send(.init(text: "hello"))
    try await chat.send(.init(text: "grüße 😀", loud: true))
    var heard: [StreamingAPI.Heard] = []
    for try await message in chat.messages {
        heard.append(message)
        if heard.count == 2 { break }
    }
    try expectEqual(
        heard,
        [.init(from: "Ada & Ü", text: "hello", seq: 0), .init(from: "Ada & Ü", text: "GRÜSSE 😀", seq: 1)])
    let bad = try await expectError(VeldAPI.ValidationError.self, "a message that breaks the contract") {
        try await chat.send(.init(text: ""))
    }
    try expectEqual(bad.data.issues.map(\.path), ["message.text"])
    try expect(bad.context.isLocal, "it is not sent")
    chat.close()
    try await expectError(VeldTransportError.self, "a closed channel") { try await chat.send(.init(text: "x")) }

    // One direction only: the server ends the first channel, the client may only talk on the second.
    let announce = try client.announce()
    var numbers: [Int32] = []
    for try await tick in announce.messages { numbers.append(tick.n) }
    try expectEqual(numbers, [0, 1, 2])
    let sink = try client.sink()
    try await sink.send(.init(text: "one"))
    try await sink.send(.init(text: "two"))
    for try await _ in sink.messages {}

    // The error and the end of the socket come at the same moment: neither may hide the other.
    for _ in 0..<50 {
        let refused = try await expectError(StreamingAPI.NoSuchRoom.self, "a declared error") {
            for try await _ in try client.chat(.init(room: "locked")).messages {}
        }
        try expectEqual(refused.data.room, "locked")
    }
    try await checkSocketAccess(base)
}

/// Where Foundation has no WebSockets, a channel says so at once instead of waiting.
private func checkNoSockets(_ client: StreamingLiveClient) async throws {
    let channel = try client.announce()
    let read = try await expectError(VeldTransportError.self, "reading without WebSockets") {
        for try await _ in channel.messages {}
    }
    try expect(read.message.hasSuffix("could not connect"), "it says why: \(read.message)")
    let sink = try client.sink()
    try await expectError(VeldTransportError.self, "a one-way channel without WebSockets") {
        for try await _ in sink.messages {}
    }
    try await expectError(VeldTransportError.self, "sending on a channel that failed") {
        try await sink.send(.init(text: "x"))
    }
}

private func checkSocketAccess(_ base: String) async throws {
    let vault = VaultClient(ClientOptions(baseURL: base, bearer: { "good" }))
    let echo = try vault.echo()
    try await echo.send(.init(text: "in"))
    for try await message in echo.messages {
        try expectEqual(message.from, "vault")
        break
    }
    echo.close()
    let stranger = try VaultClient(ClientOptions(baseURL: base, bearer: { "bad" })).echo()
    do {
        for try await _ in stranger.messages {}
        throw Failure("a wrong token is an error")
    } catch let error as VeldAPI.Unauthorized {
        try expect(!error.context.isLocal, "the server refused it")
    } catch let error as VeldTransportError {
        try expect(error.message.hasPrefix("WS /vault/echo"), error.message)
    }
    // Cancelling the task that reads ends the loop.
    let quiet = try vault.echo()
    let task = Task { for try await _ in quiet.messages {} }
    try await Task.sleep(nanoseconds: 100_000_000)
    task.cancel()
    try await task.value
    quiet.close()
}

/// `flaky.ts` drops connections on purpose.
func checkReconnect(_ base: String) async throws {
    // A connection that lives as long as `maxDelay` counts as healthy, however slow the machine is.
    let again = Reconnect(initialDelay: 0.02, maxDelay: 5, retries: 3)
    let client = StreamingLiveClient(ClientOptions(baseURL: base))
    try await checkDrops(client, base, again, resume: "reset", always: "alwaysreset")
    #if canImport(FoundationNetworking)
        // Apple's URLSession takes an orderly close in the middle of an answer for its end
        // (spec/targets/swift.md section 7).
        try await checkDrops(client, base, again, resume: "resume", always: "always")
    #endif
    try await expectError(StreamingAPI.NoSuchRoom.self, "an answer is not tried again") {
        for try await _ in client.roomEvents(.init(room: "missing-1"), options: .init(reconnect: again)) {}
    }
    try expectEqual(try await connections(base, "missing-1").count, 1)
    if hasWebSockets { try await checkSocketReconnect(client, base, again) }
}

private func checkDrops(
    _ client: StreamingLiveClient, _ base: String, _ again: Reconnect, resume: String, always: String
) async throws {
    let ids = Box<[String]>([])
    var seen: [Int32] = []
    let options = StreamOptions(onEventId: { id in ids.change { $0.append(id) } }, reconnect: again)
    for try await tick in client.roomEvents(.init(room: "\(resume)-1"), options: options) { seen.append(tick.n) }
    try expectEqual(seen, [0, 1, 2, 3])
    try expectEqual(ids.get(), ["0", "1", "2", "3"])
    try expectEqual(try await connections(base, "\(resume)-1").map { $0["lastEventId"] }, [nil, "1"])

    let plain = try await expectError(VeldTransportError.self, "no reconnect without the option (\(resume))") {
        for try await _ in client.roomEvents(.init(room: "\(resume)-2")) {}
    }
    try expectEqual(plain.message, "GET /live/rooms/{room}/events: the stream broke")
    try await expectError(VeldTransportError.self, "the retries run out (\(always))") {
        for try await _ in client.roomEvents(.init(room: "\(always)-1"), options: .init(reconnect: again)) {}
    }
    try expectEqual(try await connections(base, "\(always)-1").count, 4)
}

private func checkSocketReconnect(_ client: StreamingLiveClient, _ base: String, _ again: Reconnect) async throws {
    var texts: [String] = []
    for try await message in try client.chat(.init(room: "resume-1"), options: .init(reconnect: again)).messages {
        texts.append(message.text)
    }
    try expectEqual(texts, ["a", "b", "c"])
    // What is sent while there is no connection waits for the next one.
    let queue = try client.chat(.init(room: "late-1"), options: .init(reconnect: again))
    try await queue.send(.init(text: "kept"))
    for try await message in queue.messages { try expectEqual(message.text, "kept") }
    try expectEqual(try await connections(base, "ws:late-1").count, 2)

    let lost = try await expectError(VeldTransportError.self, "a lost connection") {
        for try await _ in try client.chat(.init(room: "always-1")).messages {}
    }
    try expect(lost.message.hasPrefix("WS /live/chat/{room}: "), lost.message)
    try await expectError(VeldTransportError.self, "the retries run out") {
        for try await _ in try client.chat(.init(room: "always-2"), options: .init(reconnect: again)).messages {}
    }
    try expectEqual(try await connections(base, "ws:always-2").count, 4)
    try await expectError(StreamingAPI.NoSuchRoom.self, "a declared error ends the channel") {
        for try await _ in try client.chat(.init(room: "nosuch-1"), options: .init(reconnect: again)).messages {}
    }
    try expectEqual(try await connections(base, "ws:nosuch-1").count, 1)
}

/// The connections the flaky server counted for a scenario.
private func connections(_ base: String, _ key: String) async throws -> [Json] {
    guard let url = URL(string: "\(base)/__seen?key=\(key)") else { throw Failure("a URL") }
    let response = try await URLSessionTransport.shared.send(VeldRequest(method: "GET", url: url))
    var body = Data()
    for try await piece in response.body { body.append(piece) }
    return try Json.parse(String(decoding: body, as: UTF8.self)).arrayValue ?? []
}
