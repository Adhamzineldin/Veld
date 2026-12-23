import Foundation

/// A request as it goes out.
public struct VeldRequest: Sendable {
    public var method: String
    public var url: URL
    public var headers: [String: String]
    public var body: Data?
    /// How long the connection may be silent, in seconds.
    public var idleTimeout: TimeInterval

    public init(
        method: String, url: URL, headers: [String: String] = [:], body: Data? = nil,
        idleTimeout: TimeInterval = 60
    ) {
        self.method = method
        self.url = url
        self.headers = headers
        self.body = body
        self.idleTimeout = idleTimeout
    }
}

/// The status and the headers of an answer.
public struct VeldResponseInfo: Sendable, Hashable {
    public let status: Int
    private let headers: [String: String]

    public init(status: Int, headers: [String: String] = [:]) {
        self.status = status
        self.headers = Dictionary(headers.map { ($0.key.lowercased(), $0.value) }) { first, _ in first }
    }

    /// A header by its name, in any case.
    public func header(_ name: String) -> String? { headers[name.lowercased()] }

    /// The `ETag`: the version of the value, which `ifMatch` takes.
    public var etag: String? { header("ETag") }
}

/// An answer whose body arrives piece by piece.
public struct VeldResponse: Sendable {
    public let info: VeldResponseInfo
    public let body: AsyncThrowingStream<Data, any Error>

    public init(info: VeldResponseInfo, body: AsyncThrowingStream<Data, any Error>) {
        self.info = info
        self.body = body
    }

    /// An answer that is already complete, for a transport in a test.
    public init(status: Int, headers: [String: String] = [:], body: Data = Data()) {
        info = VeldResponseInfo(status: status, headers: headers)
        self.body = AsyncThrowingStream { continuation in
            if !body.isEmpty { continuation.yield(body) }
            continuation.finish()
        }
    }
}

/// What happens on a WebSocket.
public enum VeldSocketEvent: Sendable, Hashable {
    case text(String)
    /// The connection ended: with the close code of the server, or without one when it broke.
    case closed(code: Int?)
}

/// An open WebSocket.
public protocol VeldSocket: Sendable {
    func send(_ text: String) async throws
    /// Waits for the next event. After `closed` it is not called again.
    func receive() async throws -> VeldSocketEvent
    /// Closes with the code 1000. It may be called again, and after `closed`.
    func close()
}

/// How a client talks to the network. `URLSessionTransport` is the default; a test can pass its
/// own through `ClientOptions.transport`.
public protocol VeldTransport: Sendable {
    /// Sends a request and returns when the headers of the answer are there. Cancelling the task,
    /// or dropping the body, ends the request.
    func send(_ request: VeldRequest) async throws -> VeldResponse
    /// Opens a WebSocket and returns when it is open.
    func connect(_ request: VeldRequest) async throws -> any VeldSocket
}
