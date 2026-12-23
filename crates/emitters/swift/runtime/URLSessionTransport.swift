import Foundation

#if canImport(FoundationNetworking)
    import FoundationNetworking
#endif

/// The transport over `URLSession`. Bodies are read through the delegate, because
/// `URLSession.bytes` exists only on Apple platforms.
public final class URLSessionTransport: VeldTransport {
    /// The transport of every client that names no other: one connection pool, no cookies and no
    /// cache.
    public static let shared = URLSessionTransport()

    private let session: URLSession
    private let delegate = SessionDelegate()

    /// - Parameter configuration: for proxies, protocol classes or background rules of the app.
    ///   Without it cookies and the cache are off, as an API client wants.
    public init(configuration: URLSessionConfiguration? = nil) {
        let settings = configuration ?? .ephemeral
        if configuration == nil {
            settings.httpCookieStorage = nil
            settings.httpShouldSetCookies = false
            settings.urlCache = nil
            settings.requestCachePolicy = .reloadIgnoringLocalCacheData
        }
        session = URLSession(configuration: settings, delegate: delegate, delegateQueue: nil)
    }

    deinit {
        // The session keeps its delegate alive until it is told to end.
        session.finishTasksAndInvalidate()
    }

    private static func urlRequest(_ request: VeldRequest) -> URLRequest {
        var out = URLRequest(url: request.url)
        out.httpMethod = request.method
        out.httpBody = request.body
        out.timeoutInterval = request.idleTimeout
        for (name, value) in request.headers { out.setValue(value, forHTTPHeaderField: name) }
        return out
    }

    public func send(_ request: VeldRequest) async throws -> VeldResponse {
        let task = session.dataTask(with: Self.urlRequest(request))
        let (body, sink) = AsyncThrowingStream<Data, any Error>.makeStream()
        sink.onTermination = { _ in task.cancel() }
        let head = Promise<VeldResponseInfo>()
        delegate.add(Exchange(head: head, body: sink), for: task)
        task.resume()
        let info = try await withTaskCancellationHandler {
            try await head.value()
        } onCancel: {
            task.cancel()
        }
        return VeldResponse(info: info, body: body)
    }

    public func connect(_ request: VeldRequest) async throws -> any VeldSocket {
        let task = session.webSocketTask(with: Self.urlRequest(request))
        task.maximumMessageSize = 64 * 1024 * 1024
        let socket = SessionSocket(task)
        delegate.add(socket, for: task)
        task.resume()
        try await withTaskCancellationHandler {
            try await socket.handshake.value()
        } onCancel: {
            task.cancel()
        }
        return socket
    }
}

/// A value that arrives once, and everyone who waits for it.
final class Promise<Value: Sendable>: Sendable {
    private enum State {
        case waiting([CheckedContinuation<Value, any Error>])
        case done(Result<Value, any Error>)
    }

    private let state = Locked(State.waiting([]))

    /// Settles the promise. Only the first call counts.
    func resolve(_ result: Result<Value, any Error>) {
        let waiting: [CheckedContinuation<Value, any Error>] = state.withLock { state in
            guard case .waiting(let waiting) = state else { return [] }
            state = .done(result)
            return waiting
        }
        for continuation in waiting { continuation.resume(with: result) }
    }

    func value() async throws -> Value {
        try await withCheckedThrowingContinuation { continuation in
            let result: Result<Value, any Error>? = state.withLock { state in
                switch state {
                case .done(let result): return result
                case .waiting(let waiting):
                    state = .waiting(waiting + [continuation])
                    return nil
                }
            }
            if let result { continuation.resume(with: result) }
        }
    }
}

/// What a session task reports to.
private protocol TaskListener: Sendable {
    func received(_ response: HTTPURLResponse)
    func received(_ data: Data)
    func opened()
    func closed(_ code: Int, _ reason: Data?)
    func completed(_ error: (any Error)?)
}

private struct Exchange: TaskListener {
    let head: Promise<VeldResponseInfo>
    let body: AsyncThrowingStream<Data, any Error>.Continuation

    func received(_ response: HTTPURLResponse) {
        var headers: [String: String] = [:]
        for (name, value) in response.allHeaderFields { headers["\(name)"] = "\(value)" }
        head.resolve(.success(VeldResponseInfo(status: response.statusCode, headers: headers)))
    }

    func received(_ data: Data) { body.yield(data) }
    func opened() {}
    func closed(_ code: Int, _ reason: Data?) {}

    func completed(_ error: (any Error)?) {
        head.resolve(.failure(error ?? URLError(.badServerResponse)))
        body.finish(throwing: error)
    }
}

private final class SessionSocket: VeldSocket, TaskListener {
    let handshake = Promise<Void>()
    private let ended = Promise<Int?>()
    private let task: URLSessionWebSocketTask
    #if canImport(FoundationNetworking)
        private let partial = Locked("")
        /// What was still unread when the socket closed, once it has.
        private let unread = Locked<ArraySlice<URLSessionWebSocketTask.Message>?>(nil)
    #endif

    init(_ task: URLSessionWebSocketTask) {
        self.task = task
    }

    func send(_ text: String) async throws {
        try await task.send(.string(text))
    }

    func receive() async throws -> VeldSocketEvent {
        while let message = await next() {
            if let text = whole(message) { return .text(text) }
        }
        return .closed(code: await closeCode())
    }

    #if canImport(FoundationNetworking)
        /// FoundationNetworking fails every `receive` as soon as the server has closed the socket,
        /// also when messages that came before are still in its buffer, such as the error right
        /// before the close. Nothing gives them out, so they are read from the buffer itself. If a
        /// later version has no such buffer, only those messages are lost.
        private func next() async -> URLSessionWebSocketTask.Message? {
            if unread.withLock({ $0 == nil }) {
                if let message = try? await task.receive() { return message }
                let buffer = Mirror(reflecting: task).children.first { $0.label == "receiveBuffer" }
                let messages = buffer?.value as? [URLSessionWebSocketTask.Message] ?? []
                unread.withLock { $0 = messages[...] }
            }
            return unread.withLock { $0?.popFirst() }
        }
    #else
        private func next() async -> URLSessionWebSocketTask.Message? {
            try? await task.receive()
        }
    #endif

    func close() {
        task.cancel(with: .normalClosure, reason: nil)
    }

    /// The text of a message. FoundationNetworking hands out a long message in pieces; a frame of
    /// Veld is one JSON value, so pieces are joined until there is one.
    private func whole(_ message: URLSessionWebSocketTask.Message) -> String? {
        let text: String
        switch message {
        case .string(let value): text = value
        case .data(let data): text = String(decoding: data, as: UTF8.self)
        @unknown default: return nil
        }
        #if canImport(FoundationNetworking)
            return partial.withLock { partial in
                partial += text
                var parser = JsonParser(Array(partial.utf8))
                if (try? parser.document()) == nil && parser.isAtEnd { return nil }
                defer { partial = "" }
                return partial
            }
        #else
            return text
        #endif
    }

    /// The delegate hears why the socket ended a moment before or after `receive` fails.
    private func closeCode() async -> Int? {
        let ended = self.ended
        let limit = Task {
            try await Task.sleep(nanoseconds: 2_000_000_000)
            ended.resolve(.success(nil))
        }
        defer { limit.cancel() }
        return (try? await ended.value()) ?? nil
    }

    func received(_ response: HTTPURLResponse) {}
    func received(_ data: Data) {}

    func opened() { handshake.resolve(.success(())) }

    func closed(_ code: Int, _ reason: Data?) {
        #if canImport(FoundationNetworking)
            // FoundationNetworking reports a connection that broke with the code 0, or as a normal
            // close without a reason. A close of the server always has one there, if only an empty one.
            let isBroken = code == 0 || reason == nil
        #else
            let isBroken = false
        #endif
        ended.resolve(.success(isBroken ? nil : code))
    }

    func completed(_ error: (any Error)?) {
        handshake.resolve(.failure(error ?? URLError(.cannotConnectToHost)))
        ended.resolve(.success(nil))
    }
}

private final class SessionDelegate: NSObject, URLSessionDataDelegate, URLSessionWebSocketDelegate {
    private let listeners = Locked<[Int: any TaskListener]>([:])

    func add(_ listener: any TaskListener, for task: URLSessionTask) {
        listeners.withLock { $0[task.taskIdentifier] = listener }
    }

    private func listener(_ task: URLSessionTask) -> (any TaskListener)? {
        listeners.withLock { $0[task.taskIdentifier] }
    }

    func urlSession(
        _ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse,
        completionHandler: @escaping @Sendable (URLSession.ResponseDisposition) -> Void
    ) {
        if let response = response as? HTTPURLResponse { listener(dataTask)?.received(response) }
        completionHandler(.allow)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        listener(dataTask)?.received(data)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) {
        listeners.withLock { $0.removeValue(forKey: task.taskIdentifier) }?.completed(error)
    }

    func urlSession(
        _ session: URLSession, webSocketTask: URLSessionWebSocketTask, didOpenWithProtocol protocol: String?
    ) {
        listener(webSocketTask)?.opened()
    }

    func urlSession(
        _ session: URLSession, webSocketTask: URLSessionWebSocketTask,
        didCloseWith closeCode: URLSessionWebSocketTask.CloseCode, reason: Data?
    ) {
        listener(webSocketTask)?.closed(closeCode.rawValue, reason)
    }
}
