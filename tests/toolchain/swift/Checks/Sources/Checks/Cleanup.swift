import Contracts
import Foundation

/// Opens sockets that the test plays by hand, and counts how many were closed.
final class FakeSockets: VeldTransport {
    let sent = Box<[String]>([])
    let opened = Box(0)
    let closed = Box(0)
    private let frames: [VeldSocketEvent]

    /// `frames` arrive on every connection, which then stays open.
    init(_ frames: [VeldSocketEvent] = []) { self.frames = frames }

    func send(_ request: VeldRequest) async throws -> VeldResponse { throw Failure("no HTTP here") }

    func connect(_ request: VeldRequest) async throws -> any VeldSocket {
        opened.change { $0 += 1 }
        return Socket(owner: self, frames: Box(frames[...]))
    }

    private struct Socket: VeldSocket {
        let owner: FakeSockets
        let frames: Box<ArraySlice<VeldSocketEvent>>

        func send(_ text: String) async throws { owner.sent.change { $0.append(text) } }

        func receive() async throws -> VeldSocketEvent {
            let next = Box<VeldSocketEvent?>(nil)
            frames.change { next.set($0.popFirst()) }
            if let frame = next.get() { return frame }
            try await Task.sleep(nanoseconds: 60_000_000_000)
            return .closed(code: nil)
        }

        func close() { owner.closed.change { $0 += 1 } }
    }
}

/// Waits until `condition` holds, at most five seconds.
func eventually(_ what: String, _ condition: () -> Bool) async throws {
    for _ in 0..<500 where !condition() { try await Task.sleep(nanoseconds: 10_000_000) }
    try expect(condition(), "\(what): not within five seconds")
}

/// Every connection is given back, however a stream or a channel ends.
func checkCleanup() async throws {
    try await checkStreamsAreClosed()
    try await checkSocketsAreClosed()
    try await checkOrder()
    try await checkOpening()
}

private let tick = #"data: {"n":1,"label":"a","when":"2026-01-01T00:00:00Z"}"# + "\n\n"

/// Answers with two items and stays open. `ended` counts the bodies that nobody reads any more.
private func openStream(_ ended: Box<Int>, _ body: String = tick + tick) -> StreamingLiveClient {
    let transport = FakeTransport { _ in
        let (body_, sink) = AsyncThrowingStream<Data, any Error>.makeStream()
        sink.onTermination = { _ in ended.change { $0 += 1 } }
        sink.yield(Data(body.utf8))
        return VeldResponse(info: .init(status: 200), body: body_)
    }
    return StreamingLiveClient(ClientOptions(baseURL: "http://x", transport: transport))
}

private func checkStreamsAreClosed() async throws {
    let left = Box(0)
    for try await _ in openStream(left).forever() { break }
    try await eventually("leaving the loop closes the connection") { left.get() == 1 }

    let cancelled = Box(0)
    let seen = Box(0)
    let reader = Task {
        for try await _ in openStream(cancelled).forever() { seen.change { $0 += 1 } }
    }
    try await eventually("two items") { seen.get() == 2 }
    reader.cancel()
    // As documented: a cancelled stream ends without an error.
    try await reader.value
    try await eventually("cancelling closes the connection") { cancelled.get() == 1 }

    let bad = Box(0)
    try await expectError(VeldTransportError.self, "an item that is not JSON") {
        for try await _ in openStream(bad, "data: {\n\n").forever() {}
    }
    try await eventually("an error closes the connection") { bad.get() == 1 }
}

private func checkSocketsAreClosed() async throws {
    func chat(_ transport: FakeSockets) throws -> WsChannel<StreamingAPI.Say, StreamingAPI.Heard> {
        try StreamingLiveClient(ClientOptions(baseURL: "http://x", transport: transport)).chat(.init(room: "a"))
    }
    let error =
        #"{"error":{"type":"\#(StreamingAPI.NoSuchRoom.sig)","title":"NoSuchRoom","status":404,"data":{"room":"a"}}}"#
    let frames = [
        ("a frame that is not JSON", "{"), ("a frame of another kind", "{}"),
        ("an answer that breaks the contract", #"{"data":{}}"#), ("a typed error", error),
    ]
    var failures: [String] = []
    for (what, frame) in frames {
        let transport = FakeSockets([.text(frame)])
        let channel = try chat(transport)
        do {
            for try await _ in channel.messages {}
            failures.append("\(what): no error")
        } catch {}
        do {
            try await eventually("\(what) closes the socket") { transport.closed.get() > 0 }
        } catch { failures.append("\(error)") }
        do {
            try await channel.send(.init(text: "x"))
            failures.append("\(what): a message is taken afterwards")
        } catch {}
    }
    try expect(failures.isEmpty, failures.joined(separator: "\n"))

    let closing = FakeSockets()
    let channel = try chat(closing)
    try await eventually("a connection") { closing.opened.get() == 1 }
    channel.close()
    channel.close()
    for try await _ in channel.messages {}
    try await eventually("close() closes the socket") { closing.closed.get() > 0 }

    let dropped = FakeSockets()
    do {
        let short = try chat(dropped)
        try await short.send(.init(text: "x"))
        try await eventually("a message") { dropped.sent.get().count == 1 }
    }
    try await eventually("a channel nobody holds closes") { dropped.closed.get() > 0 }
}

/// Messages sent while the socket opens arrive in the order they were sent.
private func checkOrder() async throws {
    let transport = FakeSockets()
    let client = StreamingLiveClient(ClientOptions(baseURL: "http://x", transport: transport))
    let channel = try client.chat(.init(room: "a"))
    for n in 0..<40 { try await channel.send(.init(text: "m\(n)")) }
    try await eventually("all messages") { transport.sent.get().count == 40 }
    let want = (0..<40).map { #"{"text":"m\#($0)"}"# }
    try expectEqual(transport.sent.get(), want, "the order")
    channel.close()
}

/// A server that takes the request and never answers: opening ends with the time limit of a call.
private struct SilentTransport: VeldTransport {
    let cancelled = Box(0)

    private func wait() async throws -> Never {
        do {
            while true { try await Task.sleep(nanoseconds: 1_000_000_000) }
        } catch {
            cancelled.change { $0 += 1 }
            throw error
        }
    }

    func send(_ request: VeldRequest) async throws -> VeldResponse { try await wait() }
    func connect(_ request: VeldRequest) async throws -> any VeldSocket { try await wait() }
}

private func checkOpening() async throws {
    let transport = SilentTransport()
    let client = StreamingLiveClient(ClientOptions(baseURL: "http://x", timeout: 0.1, transport: transport))
    let stream = try await expectError(VeldTransportError.self, "a stream") {
        for try await _ in client.forever() {}
    }
    try expectEqual(stream.message, "GET /live/forever timed out after 100 ms")
    let socket = try await expectError(VeldTransportError.self, "a WebSocket") {
        for try await _ in try client.chat(.init(room: "a")).messages {}
    }
    try expectEqual(socket.message, "WS /live/chat/{room} timed out after 100 ms")
    try expectEqual(transport.cancelled.get(), 2, "both attempts are given up")

    // A token that never comes counts as well.
    let vault = VaultClient(
        ClientOptions(
            baseURL: "http://x", bearer: { try await Task.sleep(nanoseconds: 60_000_000_000); return "" },
            timeout: 0.1, transport: FakeSockets()))
    let token = try await expectError(VeldTransportError.self, "a WebSocket without a token") {
        for try await _ in try vault.echo().messages {}
    }
    try expect(token.message.hasSuffix("timed out after 100 ms"), token.message)
}
