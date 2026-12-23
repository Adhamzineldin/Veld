import Foundation

/// A user name and a password.
public struct BasicCredentials: Sendable, Hashable {
    public var username: String
    public var password: String

    public init(username: String, password: String) {
        self.username = username
        self.password = password
    }
}

/// The server follows another version of the contract than this client.
public struct ContractMismatch: Sendable, Hashable {
    public let service: String
    /// The rules digest this client was generated with.
    public let clientDigest: String
    /// The digest the server sent.
    public let serverDigest: String
}

/// How to reach a server. Only `baseURL` is required; the credentials are asked for on every
/// request, so they can be refreshed.
public struct ClientOptions: Sendable {
    /// The address of the server, such as `https://api.example.com`.
    public var baseURL: String
    /// The token of an endpoint with bearer authentication.
    public var bearer: (@Sendable () async throws -> String)?
    public var basic: (@Sendable () async throws -> BasicCredentials)?
    public var apiKey: (@Sendable () async throws -> String)?
    /// Headers for every request, such as `Accept-Language`.
    public var headers: (@Sendable () async throws -> [String: String])?
    /// Check constraints and rules before sending.
    public var validate = true
    /// Check rules before sending. They only stop a request while the server has the same rules.
    public var rules = true
    /// The time limit of a call in seconds, in place of the one in the contract, and the time a
    /// stream or a WebSocket has to open.
    public var timeout: TimeInterval?
    /// Wait and send once more when the server answers `429` with a `retryAfter` that fits in the
    /// time limit of the call. Only for a `get` or an `@idempotent` endpoint with a `@limit`; with
    /// `false`, and for every other call, the typed error comes at once.
    public var retryOnLimit = true
    /// Called once for every version of the rules the server turns out to have.
    public var onContractMismatch: (@Sendable (ContractMismatch) -> Void)?
    /// How the client waits, in seconds. For tests.
    public var sleep: @Sendable (TimeInterval) async throws -> Void
    public var transport: any VeldTransport

    public init(
        baseURL: String,
        bearer: (@Sendable () async throws -> String)? = nil,
        basic: (@Sendable () async throws -> BasicCredentials)? = nil,
        apiKey: (@Sendable () async throws -> String)? = nil,
        headers: (@Sendable () async throws -> [String: String])? = nil,
        validate: Bool = true,
        rules: Bool = true,
        timeout: TimeInterval? = nil,
        retryOnLimit: Bool = true,
        onContractMismatch: (@Sendable (ContractMismatch) -> Void)? = nil,
        transport: any VeldTransport = URLSessionTransport.shared
    ) {
        self.baseURL = baseURL
        self.bearer = bearer
        self.basic = basic
        self.apiKey = apiKey
        self.headers = headers
        self.validate = validate
        self.rules = rules
        self.timeout = timeout
        self.retryOnLimit = retryOnLimit
        self.onContractMismatch = onContractMismatch
        self.transport = transport
        sleep = { @Sendable seconds in try await Task.sleep(nanoseconds: UInt64(max(0, seconds) * 1_000_000_000)) }
    }
}

/// Options of one call.
public struct CallOptions: Sendable {
    /// The time limit of the call in seconds.
    public var timeout: TimeInterval?
    /// Receives the status and the headers of the answer, such as its `ETag`.
    public var onResponse: (@Sendable (VeldResponseInfo) -> Void)?

    public init(timeout: TimeInterval? = nil, onResponse: (@Sendable (VeldResponseInfo) -> Void)? = nil) {
        self.timeout = timeout
        self.onResponse = onResponse
    }
}

/// How a stream or a WebSocket tries again after its connection failed.
public struct Reconnect: Sendable, Hashable {
    /// The first wait in seconds. It doubles with every failure.
    public var initialDelay: TimeInterval
    public var maxDelay: TimeInterval
    /// How many failures in a row are tried again.
    public var retries: Int

    public init(initialDelay: TimeInterval = 1, maxDelay: TimeInterval = 30, retries: Int = 10) {
        self.initialDelay = initialDelay
        self.maxDelay = maxDelay
        self.retries = retries
    }

    /// The wait before the attempt after `failures` failures.
    func delay(after failures: Int) -> TimeInterval {
        min(maxDelay, initialDelay * pow(2, Double(min(failures, 30))))
    }
}

/// Options of one event stream.
public struct StreamOptions: Sendable {
    /// Resume after this event.
    public var lastEventId: String?
    /// Receives the id of every event, to resume from it later.
    public var onEventId: (@Sendable (String) -> Void)?
    /// Try again when the connection fails. Off without it.
    public var reconnect: Reconnect?
    public var onResponse: (@Sendable (VeldResponseInfo) -> Void)?

    public init(
        lastEventId: String? = nil, onEventId: (@Sendable (String) -> Void)? = nil,
        reconnect: Reconnect? = nil, onResponse: (@Sendable (VeldResponseInfo) -> Void)? = nil
    ) {
        self.lastEventId = lastEventId
        self.onEventId = onEventId
        self.reconnect = reconnect
        self.onResponse = onResponse
    }
}

/// Options of one WebSocket.
public struct WsOptions: Sendable {
    /// Try again when the connection fails. Off without it.
    public var reconnect: Reconnect?

    public init(reconnect: Reconnect? = nil) {
        self.reconnect = reconnect
    }
}

/// The version a change is based on: the server refuses the call with `PreconditionFailed` when
/// the value has another one.
public enum IfMatch: Sendable, Hashable, ExpressibleByIntegerLiteral {
    case version(Int64)
    /// Any version (`*`).
    case any

    public init(integerLiteral value: Int64) { self = .version(value) }
    public init(_ version: Int64) { self = .version(version) }
    public init(_ version: Int32) { self = .version(Int64(version)) }

    var text: String {
        switch self {
        case .version(let version): return "\"\(version)\""
        case .any: return "*"
        }
    }
}
