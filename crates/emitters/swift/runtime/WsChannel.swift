import Foundation

/// A typed WebSocket. It connects by itself; messages sent before it is open wait for it.
///
///     let chat = try client.chat(.init(room: "a"))
///     try await chat.send(.init(text: "hello"))
///     for try await heard in chat.messages { print(heard.text) }
///
/// `messages` ends when the server closes normally or `close()` is called, and throws the typed
/// error of the contract, or a `VeldTransportError` when the connection breaks. The channel closes
/// when nobody holds it or its `messages` any more.
public final class WsChannel<In: Sendable, Out: Sendable>: Sendable {
    /// What the server sends. For one reader.
    public let messages: WsMessages<Out>

    private let link: SocketLink
    private let write: @Sendable (In) throws -> Json

    init(
        _ core: ClientCore, _ endpoint: Endpoint, _ request: RequestParts, _ options: WsOptions,
        schema: VeldSchema, write: @escaping @Sendable (In) -> Json,
        read: @escaping @Sendable (VeldReader) throws -> Out
    ) throws {
        try core.check(endpoint, request)
        let (messages, sink) = AsyncThrowingStream<Out, any Error>.makeStream()
        self.write = { message in
            let json = write(message)
            try core.check(endpoint, message: json, schema)
            return json
        }
        let link = SocketLink(core, endpoint, request, options) { event in
            switch event {
            case .frame(let json): sink.yield(try core.decode(endpoint, json, read))
            case .end(let error): sink.finish(throwing: error)
            }
        }
        self.link = link
        self.messages = WsMessages(stream: messages, owner: SocketOwner(link))
        link.start()
    }

    /// Checks a message and sends it. While the connection is being made it waits in a queue.
    ///
    /// - Throws: the `ValidationError` of the contract for a message that breaks it, and
    ///   `VeldTransportError` when the channel is closed.
    public func send(_ message: In) async throws {
        try await link.send(write(message).canonicalText)
    }

    /// Closes the channel. `messages` ends without an error.
    public func close() {
        link.close()
    }
}

/// What the server sends over a `WsChannel`. Reading it keeps the channel open.
public struct WsMessages<Element: Sendable>: AsyncSequence, Sendable {
    fileprivate let stream: AsyncThrowingStream<Element, any Error>
    fileprivate let owner: SocketOwner

    public func makeAsyncIterator() -> Iterator {
        Iterator(base: stream.makeAsyncIterator(), owner: owner)
    }

    public struct Iterator: AsyncIteratorProtocol {
        fileprivate var base: AsyncThrowingStream<Element, any Error>.Iterator
        fileprivate let owner: SocketOwner

        public mutating func next() async throws -> Element? {
            defer { withExtendedLifetime(owner) {} }
            return try await base.next()
        }
    }
}

/// Closes the connection when the channel, its messages and their reader are all gone.
private final class SocketOwner: Sendable {
    private let link: SocketLink

    init(_ link: SocketLink) { self.link = link }

    deinit { link.close() }
}

/// The side of a channel that has no messages.
enum NoMessages {
    @Sendable static func write(_ message: Never) -> Json {}
    @Sendable static func read(_ reader: VeldReader) throws -> Never {
        throw VeldTransportError("the contract has no messages from the server here")
    }
}

/// The connection under a `WsChannel`: opens it, opens it again when that is wanted, and keeps the
/// messages that cannot be sent yet.
private final class SocketLink: Sendable {
    enum Event {
        case frame(Json)
        case end((any Error)?)
    }

    private struct State {
        var socket: (any VeldSocket)?
        /// Counts the sockets, to tell a new one from the one before it.
        var generation = 0
        var outbox: ArraySlice<String> = []
        var isSending = false
        var isClosed = false
        var pump: Task<Void, Never>?
    }

    private let core: ClientCore
    private let endpoint: Endpoint
    private let request: RequestParts
    private let reconnect: Reconnect?
    private let report: @Sendable (Event) throws -> Void
    private let state = Locked(State())

    init(
        _ core: ClientCore, _ endpoint: Endpoint, _ request: RequestParts, _ options: WsOptions,
        report: @escaping @Sendable (Event) throws -> Void
    ) {
        self.core = core
        self.endpoint = endpoint
        self.request = request
        reconnect = options.reconnect
        self.report = report
    }

    func start() {
        let pump = Task { await run() }
        state.withLock { $0.pump = pump }
    }

    func close() { end(nil) }

    /// Ends the channel once. Later calls do nothing.
    private func end(_ error: (any Error)?) {
        let last: State? = state.withLock { state in
            if state.isClosed { return nil }
            let last = state
            state.isClosed = true
            state.socket = nil
            state.outbox = []
            return last
        }
        guard let last else { return }
        last.socket?.close()
        last.pump?.cancel()
        try? report(.end(error))
    }

    func send(_ text: String) async throws {
        let isClosed = state.withLock { state in
            if !state.isClosed { state.outbox.append(text) }
            return state.isClosed
        }
        if isClosed { throw VeldTransportError("\(endpoint.name): the WebSocket is closed") }
        await flush()
    }

    /// Sends what waits, one message at a time and in order. A message that could not be sent stays
    /// for the next connection.
    private func flush() async {
        while true {
            let next: (any VeldSocket, Int, String)? = state.withLock { state in
                guard !state.isSending, let socket = state.socket, let text = state.outbox.first else { return nil }
                state.isSending = true
                return (socket, state.generation, text)
            }
            guard let (socket, generation, text) = next else { return }
            let isSent: Bool
            do {
                try await socket.send(text)
                isSent = true
            } catch {
                isSent = false
            }
            state.withLock { state in
                state.isSending = false
                if isSent {
                    state.outbox = state.outbox.dropFirst()
                } else if state.generation == generation {
                    // The reader hears that the connection broke and opens the next one, unless it has.
                    state.socket = nil
                }
            }
        }
    }

    /// Keeps a connection open until the channel ends.
    private func run() async {
        var failures = 0
        while !state.withLock({ $0.isClosed }) {
            var lost: any Error
            do {
                let socket = try await core.openSocket(endpoint, request)
                let opened = Date()
                let isClosed = state.withLock { state in
                    if !state.isClosed {
                        state.socket = socket
                        state.generation += 1
                    }
                    return state.isClosed
                }
                if isClosed { return socket.close() }
                let sender = Task { await flush() }
                // However reading ends: the server keeps a connection open that nobody closes.
                defer {
                    sender.cancel()
                    socket.close()
                }
                let (code, isHealthy) = try await read(socket)
                if code == 1000 || code == 1005 { return end(nil) }
                if isHealthy || Date().timeIntervalSince(opened) >= reconnect?.maxDelay ?? 0 { failures = 0 }
                let reason = code.map { "the WebSocket closed (code \($0))" } ?? "the connection was lost"
                lost = VeldTransportError("\(endpoint.name): \(reason)", cause: nil, isConnectionFailure: true)
            } catch {
                lost = error
            }
            state.withLock { $0.socket = nil }
            guard let policy = reconnect, failures < policy.retries,
                (lost as? VeldTransportError)?.isConnectionFailure == true
            else { return end(lost) }
            try? await core.options.sleep(policy.delay(after: failures))
            failures += 1
        }
    }

    /// Reads frames until the socket closes. Gives the close code and whether a frame came.
    private func read(_ socket: any VeldSocket) async throws -> (code: Int?, isHealthy: Bool) {
        var isHealthy = false
        while true {
            switch try await socket.receive() {
            case .closed(let code): return (code, isHealthy)
            case .text(let text):
                isHealthy = true
                guard let frame = try? Json.parse(text) else {
                    throw VeldTransportError("\(endpoint.name): a frame is not valid JSON")
                }
                if let error = frame["error"] {
                    throw core.failure(endpoint, 0, error)
                } else if let data = frame["data"] {
                    try report(.frame(data))
                } else {
                    throw VeldTransportError("\(endpoint.name): unrecognised frame")
                }
            }
        }
    }
}
