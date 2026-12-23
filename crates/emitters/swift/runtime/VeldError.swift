import Foundation

/// An error the contract declares. Catch the generated type to read its `data`:
///
///     catch let error as OrdersAPI.NotFound { print(error.data.resource ?? "") }
public protocol VeldError: Error, VeldValue, CustomStringConvertible {
    associatedtype Payload: Sendable, Hashable

    /// The fields of the error.
    var data: Payload { get }
    /// What the error carries besides its fields: `status`, `op`, `violations`, `isLocal`.
    var context: VeldErrorContext { get set }
    /// The name of the error in the contract.
    static var title: String { get }

    init(_ data: Payload, status: Int)

    static func readPayload(_ reader: VeldReader) throws -> Payload
    static func writePayload(_ value: Payload) -> Json
}

/// What an error carries besides its fields.
public struct VeldErrorContext: Sendable, Hashable {
    /// The HTTP status the error came with.
    public var status: Int
    /// The signature of the operation that failed.
    public var op: String?
    /// The rules that were broken, when the server or the local check says so.
    public var violations: [Violation]
    /// Whether this client raised the error before it sent anything.
    public var isLocal: Bool

    public init(status: Int, op: String? = nil, violations: [Violation] = [], isLocal: Bool = false) {
        self.status = status
        self.op = op
        self.violations = violations
        self.isLocal = isLocal
    }
}

extension VeldError {
    /// The HTTP status the error came with.
    public var status: Int { context.status }
    /// The signature of the operation that failed.
    public var op: String? { context.op }
    /// The rules that were broken, when the server or the local check says so.
    public var violations: [Violation] { context.violations }
    /// Whether this client raised the error before it sent anything.
    public var isLocal: Bool { context.isLocal }
    public var title: String { Self.title }
    public var description: String { "\(Self.title) (HTTP \(status))" }

    public static func read(_ reader: VeldReader) throws -> Self {
        Self(try readPayload(reader), status: 0)
    }

    public static func write(_ value: Self) -> Json { writePayload(value.data) }

    /// Whether `error` is this error of the contract, from any operation and any generated package.
    public static func matches(_ error: any Error) -> Bool {
        guard let error = error as? any VeldError else { return false }
        return type(of: error).sig == sig
    }
}

/// A failure answer that is no error the contract declares for the operation, such as the page of
/// a proxy.
public struct VeldHttpError: Error, Sendable, Hashable, CustomStringConvertible {
    public let status: Int
    /// The body as it came.
    public let body: String

    public init(status: Int, body: String) {
        self.status = status
        self.body = body
    }

    /// The body as JSON, `nil` when it is not.
    public var json: Json? { try? Json.parse(body) }

    public var description: String { "HTTP \(status)" }
}

/// There is no usable answer: no connection, a timeout, or a body that does not fit the contract.
/// The message names the operation and never a value.
public struct VeldTransportError: Error, Sendable, CustomStringConvertible {
    public let message: String
    /// The error of the platform, when there is one.
    public let cause: (any Error)?
    /// Whether the connection failed, so that a stream may try again.
    let isConnectionFailure: Bool

    public init(_ message: String, cause: (any Error)? = nil) {
        self.init(message, cause: cause, isConnectionFailure: false)
    }

    init(_ message: String, cause: (any Error)?, isConnectionFailure: Bool) {
        self.message = message
        self.cause = cause
        self.isConnectionFailure = isConnectionFailure
    }

    public var description: String { message }
}

/// A rule of the contract that a value breaks.
public struct Violation: Sendable, Hashable {
    /// The id of the rule.
    public let rule: String
    /// Where the value with the rule is.
    public let path: String
    /// The wire names of the fields the rule reads.
    public let fields: [String]
    public let message: String
    /// `overflow`, `division_by_zero` or `non_finite` when the rule could not be evaluated.
    public let error: String?
    /// The key of the message in the message catalogs.
    public var messageKey: String?

    public init(
        rule: String, path: String, fields: [String], message: String, error: String? = nil,
        messageKey: String? = nil
    ) {
        self.rule = rule
        self.path = path
        self.fields = fields
        self.message = message
        self.error = error
        self.messageKey = messageKey
    }

    init?(_ json: Json) {
        guard let rule = json["rule"]?.stringValue, let path = json["path"]?.stringValue else { return nil }
        let error = json["error"]?.stringValue
        self.init(
            rule: rule, path: path, fields: json["fields"]?.arrayValue?.compactMap(\.stringValue) ?? [],
            message: json["message"]?.stringValue ?? "",
            error: error.flatMap { RuleError(rawValue: $0) }?.rawValue,
            messageKey: json["messageKey"]?.stringValue)
    }

    /// The violation as one of the `issues` of a `ValidationError`.
    var issue: Issue { Issue(path: path, code: error == nil ? "rule" : "rule_error", message: message) }
}
