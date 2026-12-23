import Foundation

/// A type of the contract. `sig` is its signature: two types with one signature are the same type
/// in every generated package, whatever they are called there.
public protocol VeldValue: Sendable, Hashable {
    /// The signature of the declaration, as the contract compiler computed it.
    static var sig: String { get }

    /// The shape and the constraints of the type.
    static var schema: VeldSchema { get }

    /// Reads the wire form. Use `decode(_:)`, which wraps it.
    static func read(_ reader: VeldReader) throws -> Self

    /// The canonical wire form of a value.
    static func write(_ value: Self) -> Json
}

extension VeldValue {
    /// Decodes a value from its wire form: defaults are applied and unknown members ignored.
    /// Constraints are not checked; `validate()` does that.
    ///
    /// - Throws: `VeldTransportError` that names the member that does not fit, never its value.
    public static func decode(_ json: Json) throws -> Self {
        try read(VeldReader(json))
    }

    /// Decodes a value from JSON text.
    public static func decode(text: String) throws -> Self {
        do {
            return try decode(Json.parse(text))
        } catch let error as JsonError {
            throw VeldTransportError("the text is not valid JSON", cause: error)
        }
    }

    /// The wire form.
    public func json() -> Json {
        Self.write(self)
    }

    /// The canonical text (RFC 8785 over the wire form), the same bytes in every Veld target.
    public func canonical() -> String {
        json().canonicalText
    }

    /// The problems the value has with the constraints of the contract (`@min`, `@length`,
    /// `@pattern`, ...). Empty when it has none.
    public func validate() -> [Issue] {
        var issues: [Issue] = []
        Self.schema.validate(json(), "$", &issues)
        return issues
    }
}

/// Whether two values are equal across packages: one signature, for errors one operation, and the
/// same canonical text (`spec/ir.md` section 5.4).
public func same(_ a: any VeldValue, _ b: any VeldValue) -> Bool {
    guard type(of: a).sig == type(of: b).sig, a.canonical() == b.canonical() else { return false }
    return (a as? any VeldError)?.op == (b as? any VeldError)?.op
}

/// The wire form of a value and where it is in the message, for the errors of decoding.
public struct VeldReader {
    let json: Json
    let path: String

    init(_ json: Json, _ path: String = "") {
        self.json = json
        self.path = path
    }

    func fail(_ expected: String) -> VeldTransportError {
        VeldTransportError(path.isEmpty ? "the value \(expected)" : "`\(path)` \(expected)")
    }

    private func child(_ json: Json, _ name: String) -> VeldReader {
        VeldReader(json, path.isEmpty ? name : path + "." + name)
    }

    func object() throws -> JsonObject {
        guard case .object(let object) = json else { throw fail("must be an object") }
        return object
    }

    /// A member that must be there.
    func required<T>(_ name: String, _ read: (VeldReader) throws -> T) throws -> T {
        guard let value = try object()[name] else {
            throw child(.null, name).fail("is required")
        }
        return try read(child(value, name))
    }

    /// A member that may be missing. `null` counts as missing.
    func optional<T>(_ name: String, _ read: (VeldReader) throws -> T) throws -> T? {
        guard let value = try object()[name], value != .null else { return nil }
        return try read(child(value, name))
    }

    /// A union with a discriminator this client does not know.
    func unknownArm(_ discriminator: String) -> VeldTransportError {
        child(.null, discriminator).fail("is not a value this client knows")
    }

    /// An optional member of the type `json`, where `null` is a value.
    func optionalJson(_ name: String) throws -> Json? {
        try object()[name]
    }

    /// A member with a default.
    func value<T>(_ name: String, _ read: (VeldReader) throws -> T, default fallback: T) throws -> T {
        guard let value = try object()[name] else { return fallback }
        return try read(child(value, name))
    }

    fileprivate func items() throws -> [VeldReader] {
        guard case .array(let items) = json else { throw fail("must be an array") }
        return items.enumerated().map { VeldReader($1, "\(path)[\($0)]") }
    }
}

/// How each type of the language is read from its wire form.
enum Read {
    static func string(_ r: VeldReader) throws -> String {
        guard case .string(let text) = r.json else { throw r.fail("must be a valid string") }
        return text
    }

    private static func parsed<T>(_ r: VeldReader, _ kind: String, _ parse: (String) -> T?) throws -> T {
        guard case .string(let text) = r.json, let value = parse(text) else {
            throw r.fail("must be a valid \(kind)")
        }
        return value
    }

    static func int(_ r: VeldReader) throws -> Int32 {
        guard case .number(let number) = r.json, let value = Int32(exactly: number) else {
            throw r.fail("must be a valid int")
        }
        return value
    }

    static func long(_ r: VeldReader) throws -> Int64 { try parsed(r, "long", Scalars.long) }

    static func float(_ r: VeldReader) throws -> Double {
        guard case .number(let number) = r.json else { throw r.fail("must be a valid float") }
        return number
    }

    static func bool(_ r: VeldReader) throws -> Bool {
        guard case .bool(let value) = r.json else { throw r.fail("must be a valid bool") }
        return value
    }

    static func decimal(_ r: VeldReader) throws -> VeldDecimal { try parsed(r, "decimal") { VeldDecimal($0) } }
    static func date(_ r: VeldReader) throws -> VeldDate { try parsed(r, "date") { VeldDate($0) } }
    static func time(_ r: VeldReader) throws -> VeldTime { try parsed(r, "time") { VeldTime($0) } }
    static func instant(_ r: VeldReader) throws -> VeldInstant { try parsed(r, "datetime") { VeldInstant($0) } }
    static func uuid(_ r: VeldReader) throws -> UUID { try parsed(r, "uuid") { UUID(uuidString: $0) } }
    static func bytes(_ r: VeldReader) throws -> Data { try parsed(r, "bytes") { Data(base64Encoded: $0) } }
    static func json(_ r: VeldReader) throws -> Json { r.json }

    /// The value of an enum by its wire text. An unknown one is an error, never a default.
    static func enumeration<T: RawRepresentable>(_ r: VeldReader) throws -> T where T.RawValue == String {
        guard case .string(let text) = r.json, let value = T(rawValue: text) else {
            throw r.fail("is not a value this client knows")
        }
        return value
    }

    static func list<T>(_ item: @escaping (VeldReader) throws -> T) -> (VeldReader) throws -> [T] {
        { r in try r.items().map(item) }
    }

    static func map<T>(_ item: @escaping (VeldReader) throws -> T) -> (VeldReader) throws -> [String: T] {
        { r in
            var out: [String: T] = [:]
            for (name, value) in try r.object() {
                // Two names a Swift dictionary cannot tell apart must not silently become one.
                if out[name] != nil { throw r.fail("has two keys that are the same text to Swift") }
                out[name] = try item(VeldReader(value, r.path + "." + name))
            }
            return out
        }
    }

    static func page<T>(_ item: @escaping (VeldReader) throws -> T) -> (VeldReader) throws -> Page<T> {
        { r in
            Page(
                items: try r.required("items", list(item)), total: try r.required("total", long),
                page: try r.required("page", int), size: try r.required("size", int))
        }
    }
}

/// How each type of the language is written in its canonical wire form.
enum Write {
    static func string(_ value: String) -> Json { .string(value) }
    static func int(_ value: Int32) -> Json { .number(Double(value)) }
    static func long(_ value: Int64) -> Json { .string(String(value)) }
    static func float(_ value: Double) -> Json { .number(value) }
    static func bool(_ value: Bool) -> Json { .bool(value) }
    static func decimal(_ value: VeldDecimal) -> Json { .string(value.text) }
    static func date(_ value: VeldDate) -> Json { .string(value.text) }
    static func time(_ value: VeldTime) -> Json { .string(value.text) }
    static func instant(_ value: VeldInstant) -> Json { .string(value.text) }
    static func uuid(_ value: UUID) -> Json { .string(value.uuidString.lowercased()) }
    static func bytes(_ value: Data) -> Json { .string(value.base64EncodedString()) }
    static func json(_ value: Json) -> Json { value }

    static func enumeration<T: RawRepresentable>(_ value: T) -> Json where T.RawValue == String {
        .string(value.rawValue)
    }

    /// The value of a union: its arm with the discriminator.
    static func arm(_ discriminator: String, _ label: String, _ value: Json) -> Json {
        var object = value.objectValue ?? JsonObject()
        object[discriminator] = .string(label)
        return .object(object)
    }

    static func list<T>(_ item: @escaping (T) -> Json) -> ([T]) -> Json {
        { .array($0.map(item)) }
    }

    static func map<T>(_ item: @escaping (T) -> Json) -> ([String: T]) -> Json {
        { value in
            var object = JsonObject()
            for (name, member) in value { object[name] = item(member) }
            return .object(object)
        }
    }

    static func page<T>(_ item: @escaping (T) -> Json) -> (Page<T>) -> Json {
        { page in
            .object([
                "items": list(item)(page.items), "total": long(page.total), "page": int(page.page),
                "size": int(page.size),
            ])
        }
    }
}

extension JsonObject: ExpressibleByDictionaryLiteral {
    public init(dictionaryLiteral elements: (String, Json)...) {
        self.init()
        for (name, value) in elements { self[name] = value }
    }
}

enum Scalars {
    /// A `long` from its wire text.
    static func long(_ text: String) -> Int64? {
        let digits = text.hasPrefix("-") ? text.dropFirst() : text[...]
        guard Text.isDigits(digits), digits.utf8.count <= 19 else { return nil }
        return Int64(text)
    }
}
