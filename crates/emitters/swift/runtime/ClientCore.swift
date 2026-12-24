import Foundation

/// What the client of a service knows about it.
struct ServiceInfo: Sendable {
    let name: String
    /// The digest of the rules the client was generated with, `nil` when the service has none.
    var rulesDigest: String?
    /// The keys of the message catalogs by rule id.
    var messageKeys: [String: String] = [:]
    /// Whether the client checks requests at all (the target option `validate`).
    var validates = true
}

/// An endpoint as the client calls it.
struct Endpoint: Sendable {
    enum Auth: Sendable {
        case none
        case bearer
        case basic
        case apiKey(header: String)
    }

    /// An error the endpoint declares.
    struct Failure: Sendable {
        let sig: String
        let decode: @Sendable (VeldReader, VeldErrorContext) throws -> any VeldError

        static func of<E: VeldError>(_ type: E.Type) -> Failure {
            Failure(sig: type.sig) { reader, context in
                var error = E(try E.readPayload(reader), status: context.status)
                error.context = context
                return error
            }
        }
    }

    let sig: String
    let method: String
    let path: String
    var auth = Auth.none
    var errors: [Failure] = []
    /// The deadline in the contract, in milliseconds.
    var timeout: Int64?
    /// The endpoint has a limit and may be sent again.
    var retriesOnLimit = false

    /// For messages: the route and never the values in it.
    var name: String { "\(method) \(path)" }
}

/// The parameters of one call in wire form, in the order of the contract.
struct RequestParts: Sendable {
    enum Place: Sendable {
        case path(String)
        case query(String)
        case queryObject
        case header(String)
        case body
    }

    struct Part: Sendable {
        let place: Place
        let schema: VeldSchema
        let value: Json

        var location: String {
            switch place {
            case .path(let name): return "path." + name
            case .query(let name): return "query." + name
            case .queryObject: return "query"
            case .header(let name): return "header." + name
            case .body: return "body"
            }
        }
    }

    private(set) var parts: [Part] = []
    /// Headers that are not parameters of the contract: `If-Match` and the idempotency key.
    var headers: [(name: String, value: String)] = []

    mutating func add(_ place: Place, _ schema: VeldSchema, _ value: Json?) {
        if let value { parts.append(Part(place: place, schema: schema, value: value)) }
    }

    mutating func addHeader(_ name: String, _ value: String?) {
        if let value { headers.append((name, value)) }
    }
}

/// The calls of one service: checks, sends and decodes.
final class ClientCore: Sendable {
    /// The time limit of a call that has none, in seconds.
    static let defaultTimeout: TimeInterval = 60
    /// A stream may be silent for a long time.
    private static let streamIdleTimeout: TimeInterval = 7 * 24 * 3600

    private struct Digests {
        /// The digest of the last answer.
        var last: String?
        var seen: Set<String> = []
    }

    let options: ClientOptions
    private let service: ServiceInfo
    private let digests = Locked(Digests())

    init(_ service: ServiceInfo, _ options: ClientOptions) {
        self.service = service
        self.options = options
    }

    // MARK: Calls

    func call<T>(
        _ endpoint: Endpoint, _ request: RequestParts, _ call: CallOptions,
        _ read: (VeldReader) throws -> T
    ) async throws -> T {
        let json = try await answer(endpoint, request, call)
        guard let json else { throw VeldTransportError("\(endpoint.name): empty response body") }
        return try decode(endpoint, json, read)
    }

    func call(_ endpoint: Endpoint, _ request: RequestParts, _ call: CallOptions) async throws {
        _ = try await answer(endpoint, request, call)
    }

    private func answer(_ endpoint: Endpoint, _ request: RequestParts, _ call: CallOptions) async throws -> Json? {
        try check(endpoint, request)
        let contract = endpoint.timeout.map { TimeInterval($0) / 1000 }
        let limit = call.timeout ?? options.timeout ?? contract ?? Self.defaultTimeout
        let (info, body) = try await withLimit(limit, endpoint) {
            try await self.sendWithRetry(endpoint, request, limit)
        }
        call.onResponse?(info)
        let isSuccess = (200..<300).contains(info.status)
        let text = String(decoding: body, as: UTF8.self)
        if text.allSatisfy(\.isWhitespace) {
            if isSuccess { return nil }
            throw VeldHttpError(status: info.status, body: text)
        }
        do {
            let json = try Json.parse(text)
            if isSuccess { return json }
            throw failure(endpoint, info.status, json)
        } catch let error as JsonError {
            // The page of a proxy is an answer with a status, not a broken connection.
            if !isSuccess { throw VeldHttpError(status: info.status, body: text) }
            throw VeldTransportError(
                "\(endpoint.name): response body is not valid JSON (HTTP \(info.status))", cause: error)
        }
    }

    private func withLimit<T: Sendable>(
        _ seconds: TimeInterval, _ endpoint: Endpoint, _ body: @escaping @Sendable () async throws -> T
    ) async throws -> T {
        let milliseconds = Int64((min(seconds, 1e9) * 1000).rounded())
        return try await withThrowingTaskGroup(of: T.self) { group in
            group.addTask(operation: body)
            group.addTask {
                try await Task.sleep(nanoseconds: UInt64(max(0, milliseconds)) * 1_000_000)
                throw VeldTransportError(
                    "\(endpoint.name) timed out after \(milliseconds) ms", cause: nil, isConnectionFailure: true)
            }
            defer { group.cancelAll() }
            guard let first = try await group.next() else { throw CancellationError() }
            return first
        }
    }

    /// Sends the request, and once more after the time a `429` asks for when that is wanted,
    /// allowed and fits in the limit of the call.
    private func sendWithRetry(
        _ endpoint: Endpoint, _ request: RequestParts, _ limit: TimeInterval
    ) async throws -> (VeldResponseInfo, Data) {
        let started = Date()
        let first = try await sendOnce(endpoint, request)
        guard first.0.status == 429, endpoint.retriesOnLimit, options.retryOnLimit,
            let answer = try? Json.parse(String(decoding: first.1, as: UTF8.self)),
            let seconds = answer["data"]?["retryAfter"]?.numberValue,
            limit + started.timeIntervalSinceNow > max(0, seconds)
        else { return first }
        try await options.sleep(max(0, seconds))
        return try await sendOnce(endpoint, request)
    }

    private func sendOnce(_ endpoint: Endpoint, _ request: RequestParts) async throws -> (VeldResponseInfo, Data) {
        let response = try await open(endpoint, request, accept: "application/json", idleTimeout: 3600)
        var body = Data()
        do {
            for try await piece in response.body { body.append(piece) }
        } catch {
            throw try transportError(endpoint, "could not read the response", error)
        }
        try Task.checkCancellation()
        return (response.info, body)
    }

    private func transportError(_ endpoint: Endpoint, _ what: String, _ cause: any Error) throws -> VeldTransportError {
        try Task.checkCancellation()
        return VeldTransportError("\(endpoint.name): \(what)", cause: cause, isConnectionFailure: true)
    }

    private func open(
        _ endpoint: Endpoint, _ request: RequestParts, accept: String, idleTimeout: TimeInterval,
        extra: [String: String] = [:]
    ) async throws -> VeldResponse {
        let headers = try await headers(endpoint, request, accept).merging(extra) { $1 }
        var out = VeldRequest(
            method: endpoint.method, url: try url(endpoint, request, query: queryPairs(request)),
            headers: headers, idleTimeout: idleTimeout)
        if let body = request.parts.first(where: { if case .body = $0.place { return true } else { return false } }) {
            out.headers["Content-Type"] = "application/json"
            out.body = Data(body.value.canonicalText.utf8)
        }
        do {
            let response = try await options.transport.send(out)
            observe(response.info)
            return response
        } catch {
            try Task.checkCancellation()
            throw VeldTransportError("\(endpoint.name) failed", cause: error, isConnectionFailure: true)
        }
    }

    // MARK: Streams

    /// The time a stream or a WebSocket has to open. Once it is open it may be silent.
    private var openLimit: TimeInterval { options.timeout ?? Self.defaultTimeout }

    /// Opens an event stream. An answer that is no success is thrown as its error.
    func openStream(
        _ endpoint: Endpoint, _ request: RequestParts, lastEventId: String?,
        onResponse: (@Sendable (VeldResponseInfo) -> Void)?
    ) async throws -> AsyncThrowingStream<Data, any Error> {
        let extra = lastEventId.map { ["Last-Event-ID": $0] } ?? [:]
        let (response, body) = try await withLimit(openLimit, endpoint) {
            let response = try await self.open(
                endpoint, request, accept: "text/event-stream", idleTimeout: Self.streamIdleTimeout, extra: extra)
            onResponse?(response.info)
            var body = Data()
            if !(200..<300).contains(response.info.status) {
                for try await piece in response.body { body.append(piece) }
            }
            return (response, body)
        }
        if (200..<300).contains(response.info.status) { return response.body }
        let text = String(decoding: body, as: UTF8.self)
        guard let json = try? Json.parse(text) else {
            throw VeldHttpError(status: response.info.status, body: text)
        }
        throw failure(endpoint, response.info.status, json)
    }

    /// Opens a WebSocket. Asking the app for a token is part of the time that has.
    func openSocket(_ endpoint: Endpoint, _ request: RequestParts) async throws -> any VeldSocket {
        try await withLimit(openLimit, endpoint) {
            let request = try await self.socketRequest(endpoint, request)
            do {
                return try await self.options.transport.connect(request)
            } catch {
                try Task.checkCancellation()
                throw VeldTransportError("\(endpoint.name): could not connect", cause: error, isConnectionFailure: true)
            }
        }
    }

    /// A browser cannot set headers on a WebSocket, so the server reads the credentials and the
    /// header parameters from the query.
    private func socketRequest(_ endpoint: Endpoint, _ request: RequestParts) async throws -> VeldRequest {
        var pairs = queryPairs(request)
        for part in request.parts {
            if case .header(let name) = part.place { pairs.append((name, Self.text(part.value))) }
        }
        switch endpoint.auth {
        case .none: break
        case .bearer: if let bearer = options.bearer { pairs.append(("access_token", try await bearer())) }
        case .apiKey: if let apiKey = options.apiKey { pairs.append(("api_key", try await apiKey())) }
        case .basic:
            throw VeldTransportError(
                "\(endpoint.name): basic auth cannot be sent on a WebSocket; use bearer or an API key")
        }
        let headers = try await options.headers?() ?? [:]
        return VeldRequest(
            method: "GET", url: try url(endpoint, request, query: pairs, webSocket: true), headers: headers,
            idleTimeout: Self.streamIdleTimeout)
    }

    // MARK: Building a request

    /// `encodeURIComponent`.
    static func encode(_ text: String) -> String {
        let safe = Set("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.!~*'()".utf8)
        var out = ""
        for unit in text.utf8 {
            if safe.contains(unit) {
                out.unicodeScalars.append(Unicode.Scalar(unit))
            } else {
                let hex = String(unit, radix: 16, uppercase: true)
                out += hex.count == 1 ? "%0" + hex : "%" + hex
            }
        }
        return out
    }

    /// A scalar in a path, a query or a header.
    private static func text(_ value: Json) -> String {
        if case .string(let text) = value { return text }
        return value.canonicalText
    }

    private func queryPairs(_ request: RequestParts) -> [(String, String)] {
        var pairs: [(String, String)] = []
        func add(_ name: String, _ value: Json) {
            if case .array(let items) = value {
                pairs.append(contentsOf: items.map { (name, Self.text($0)) })
            } else {
                pairs.append((name, Self.text(value)))
            }
        }
        for part in request.parts {
            switch part.place {
            case .query(let name): add(name, part.value)
            case .queryObject:
                for (name, value) in part.value.objectValue ?? JsonObject() { add(name, value) }
            case .path, .header, .body: break
            }
        }
        // The order of equal names is the order of the values.
        return pairs.enumerated().sorted { a, b in
            if a.element.0 == b.element.0 { return a.offset < b.offset }
            return a.element.0.utf16.lexicographicallyPrecedes(b.element.0.utf16)
        }.map(\.element)
    }

    private func url(
        _ endpoint: Endpoint, _ request: RequestParts, query: [(String, String)], webSocket: Bool = false
    ) throws -> URL {
        var base = options.baseURL
        while base.hasSuffix("/") { base.removeLast() }
        let scheme = base.prefix { $0 != ":" }.lowercased()
        guard scheme == "http" || scheme == "https", base.count > scheme.count + 3 else {
            throw VeldTransportError("the base URL must be an http or https address")
        }
        if webSocket { base = "ws" + base.dropFirst(4) }
        var path = endpoint.path
        for part in request.parts {
            if case .path(let name) = part.place {
                path = path.replacingOccurrences(of: "{\(name)}", with: Self.encode(Self.text(part.value)))
            }
        }
        let pairs = query.map { Self.encode($0.0) + "=" + Self.encode($0.1) }.joined(separator: "&")
        guard let url = URL(string: base + path + (pairs.isEmpty ? "" : "?" + pairs)) else {
            throw VeldTransportError("the base URL is not a valid address")
        }
        return url
    }

    private func headers(_ endpoint: Endpoint, _ request: RequestParts, _ accept: String) async throws -> [String: String] {
        var out = ["Accept": accept]
        func set(_ name: String, _ value: String) throws {
            if value.unicodeScalars.contains(where: { $0 == "\r" || $0 == "\n" || $0 == "\0" }) {
                throw VeldTransportError("\(endpoint.name): the header `\(name)` holds a character it cannot have")
            }
            // Names do not depend on case; a later value replaces an earlier one.
            for known in out.keys where known.caseInsensitiveCompare(name) == .orderedSame { out[known] = nil }
            out[name] = value
        }
        for (name, value) in try await options.headers?() ?? [:] { try set(name, value) }
        for part in request.parts {
            if case .header(let name) = part.place { try set(name, Self.text(part.value)) }
        }
        for (name, value) in request.headers { try set(name, value) }
        switch endpoint.auth {
        case .none: break
        case .bearer:
            if let bearer = options.bearer { try set("Authorization", "Bearer " + (await bearer())) }
        case .basic:
            if let basic = options.basic {
                let who = try await basic()
                let pair = Data("\(who.username):\(who.password)".utf8)
                try set("Authorization", "Basic " + pair.base64EncodedString())
            }
        case .apiKey(let header):
            if let apiKey = options.apiKey { try set(header, await apiKey()) }
        }
        return out
    }

    // MARK: The local check

    /// Throws the `ValidationError` of the contract, before anything is sent.
    func check(_ endpoint: Endpoint, _ request: RequestParts) throws {
        guard service.validates, options.validate else { return }
        var issues: [Issue] = []
        for part in request.parts { part.schema.validate(part.value, part.location, &issues) }
        try reject(endpoint, issues)
        guard options.rules else { return }
        var violations: [Violation] = []
        for part in request.parts {
            switch part.place {
            case .body, .queryObject:
                violations += RuleCheck(isRequest: true).run(part.schema, part.value, part.location)
            case .path, .query, .header: break
            }
        }
        try reject(endpoint, violations)
    }

    /// The same check for a message that is about to be sent on a WebSocket.
    func check(_ endpoint: Endpoint, message: Json, _ schema: VeldSchema) throws {
        guard service.validates, options.validate else { return }
        var issues: [Issue] = []
        schema.validate(message, "message", &issues)
        try reject(endpoint, issues)
        guard options.rules else { return }
        try reject(endpoint, RuleCheck(isRequest: true).run(schema, message, "message"))
    }

    private func reject(_ endpoint: Endpoint, _ issues: [Issue], _ violations: [Violation] = []) throws {
        if issues.isEmpty { return }
        let found = issues.map { VeldAPI.ValidationIssue(path: $0.path, code: $0.code, message: $0.message) }
        var error = VeldAPI.ValidationError(.init(issues: found))
        error.context.op = endpoint.sig
        error.context.violations = violations
        error.context.isLocal = true
        throw error
    }

    /// Rules only stop a request while the last answer came from a server with the same rules: a
    /// server that was deployed later may have loosened them.
    private func reject(_ endpoint: Endpoint, _ violations: [Violation]) throws {
        let isTrusted = service.rulesDigest == nil || digests.withLock { $0.last } == service.rulesDigest
        guard isTrusted else { return }
        let keyed = violations.map { violation in
            var violation = violation
            violation.messageKey = service.messageKeys[violation.rule]
            return violation
        }
        try reject(endpoint, keyed.map(\.issue), keyed)
    }

    private func observe(_ info: VeldResponseInfo) {
        guard let own = service.rulesDigest else { return }
        let digest = info.header("Veld-Rules")
        let isNew = digests.withLock { digests in
            digests.last = digest
            guard let digest, digest != own else { return false }
            return digests.seen.insert(digest).inserted
        }
        if isNew, let digest {
            options.onContractMismatch?(
                ContractMismatch(service: service.name, clientDigest: own, serverDigest: digest))
        }
    }

    // MARK: Reading an answer

    func decode<T>(_ endpoint: Endpoint, _ json: Json, _ read: (VeldReader) throws -> T) throws -> T {
        do {
            return try read(VeldReader(json))
        } catch let error as VeldTransportError {
            throw VeldTransportError("\(endpoint.name): the answer does not fit the contract: \(error.message)")
        }
    }

    /// The error of a failure answer: the declared one its `type` names, else `VeldHttpError`.
    func failure(_ endpoint: Endpoint, _ status: Int, _ body: Json) -> any Error {
        guard let type = body["type"]?.stringValue,
            let declared = endpoint.errors.first(where: { $0.sig == type })
        else { return VeldHttpError(status: status, body: body.canonicalText) }
        let own = body["status"]?.numberValue.flatMap { Int(exactly: $0) } ?? 0
        let context = VeldErrorContext(
            status: own == 0 ? status : own, op: body["operation"]?.stringValue ?? endpoint.sig,
            violations: body["violations"]?.arrayValue?.compactMap { Violation($0) } ?? [])
        do {
            return try decode(endpoint, body["data"] ?? .object(JsonObject())) { try declared.decode($0, context) }
        } catch {
            return error
        }
    }
}
