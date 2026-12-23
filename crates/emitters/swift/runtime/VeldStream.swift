import Foundation

/// The typed events of a stream (Server-Sent Events). The request is sent when iteration starts
/// and ends with it: leave the loop, or cancel the task, to close the connection.
///
///     for try await tick in client.ticks(.init(count: 3)) { print(tick.n) }
///
/// A failed answer and a final `error` event are thrown as the typed error of the contract.
public struct VeldStream<Element: Sendable>: AsyncSequence, Sendable {
    let core: ClientCore
    let endpoint: Endpoint
    let request: RequestParts
    let options: StreamOptions
    let read: @Sendable (VeldReader) throws -> Element

    init(
        _ core: ClientCore, _ endpoint: Endpoint, _ request: RequestParts, _ options: StreamOptions,
        read: @escaping @Sendable (VeldReader) throws -> Element
    ) {
        self.core = core
        self.endpoint = endpoint
        self.request = request
        self.options = options
        self.read = read
    }

    public func makeAsyncIterator() -> AsyncIterator {
        AsyncIterator(stream: self, lastEventId: options.lastEventId)
    }

    public struct AsyncIterator: AsyncIteratorProtocol {
        let stream: VeldStream
        var lastEventId: String?
        private var body: AsyncThrowingStream<Data, any Error>.Iterator?
        private var parser = SseParser()
        private var waiting: ArraySlice<SseMessage> = []
        private var failures = 0
        private var isChecked = false
        private var isDone = false

        init(stream: VeldStream, lastEventId: String?) {
            self.stream = stream
            self.lastEventId = lastEventId
        }

        public mutating func next() async throws -> Element? {
            while !isDone {
                do {
                    if let message = waiting.popFirst() { return try deliver(message) }
                    try await fill()
                } catch {
                    body = nil
                    if Task.isCancelled {
                        isDone = true
                    } else if let delay = delay(after: error) {
                        failures += 1
                        parser = SseParser()
                        try? await stream.core.options.sleep(delay)
                    } else {
                        isDone = true
                        throw error
                    }
                }
            }
            return nil
        }

        /// The wait before the next attempt, `nil` when the error ends the stream.
        private func delay(after error: any Error) -> TimeInterval? {
            guard let policy = stream.options.reconnect, failures < policy.retries,
                (error as? VeldTransportError)?.isConnectionFailure == true
            else { return nil }
            return policy.delay(after: failures)
        }

        private mutating func deliver(_ message: SseMessage) throws -> Element {
            if let id = message.id {
                lastEventId = id
                stream.options.onEventId?(id)
            }
            let endpoint = stream.endpoint
            let json: Json
            do {
                json = try Json.parse(message.data)
            } catch {
                throw VeldTransportError("\(endpoint.name): an event is not valid JSON", cause: error)
            }
            if message.event == "error" { throw stream.core.failure(endpoint, 0, json) }
            let element = try stream.core.decode(endpoint, json, stream.read)
            failures = 0
            return element
        }

        /// Reads the next piece of the body, after opening the connection when there is none.
        private mutating func fill() async throws {
            if !isChecked {
                try stream.core.check(stream.endpoint, stream.request)
                isChecked = true
            }
            if body == nil {
                body = try await stream.core.openStream(
                    stream.endpoint, stream.request, lastEventId: lastEventId,
                    onResponse: stream.options.onResponse
                ).makeAsyncIterator()
            }
            do {
                if let piece = try await body?.next() {
                    waiting = parser.push(piece)[...]
                } else {
                    isDone = true
                }
            } catch {
                throw VeldTransportError(
                    "\(stream.endpoint.name): the stream broke", cause: error, isConnectionFailure: true)
            }
        }
    }
}

struct SseMessage: Sendable, Hashable {
    /// The `event:` name, `message` when there is none.
    let event: String
    /// The `data:` lines joined with a line feed.
    let data: String
    /// The last `id:` so far.
    let id: String?
}

/// Reads a `text/event-stream` body piece by piece (WHATWG HTML section 9.2). It works on bytes,
/// so a character may be cut in two between pieces.
struct SseParser: Sendable {
    private var line: [UInt8] = []
    private var data: [String] = []
    private var event = ""
    private var id: String?
    private var isFirstLine = true
    /// The last byte was a carriage return: a line feed after it belongs to it.
    private var afterReturn = false

    mutating func push(_ bytes: some Sequence<UInt8>) -> [SseMessage] {
        var out: [SseMessage] = []
        for byte in bytes {
            let isPair = afterReturn && byte == 0x0A
            afterReturn = byte == 0x0D
            if isPair { continue }
            if byte == 0x0A || byte == 0x0D {
                endLine(&out)
            } else {
                line.append(byte)
            }
        }
        return out
    }

    private mutating func endLine(_ out: inout [SseMessage]) {
        if isFirstLine && line.starts(with: [0xEF, 0xBB, 0xBF]) { line.removeFirst(3) }
        isFirstLine = false
        let text = String(decoding: line, as: UTF8.self)
        line.removeAll(keepingCapacity: true)
        if text.isEmpty {
            if !data.isEmpty {
                out.append(
                    SseMessage(event: event.isEmpty ? "message" : event, data: data.joined(separator: "\n"), id: id))
            }
            data = []
            event = ""
            return
        }
        let parts = text.split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false)
        var value = parts.count > 1 ? parts[1] : ""
        if value.hasPrefix(" ") { value.removeFirst() }
        switch parts[0] {
        case "data": data.append(String(value))
        case "event": event = String(value)
        case "id" where !value.contains("\0"): id = String(value)
        default: break
        }
    }
}
