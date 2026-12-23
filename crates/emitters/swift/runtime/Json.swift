import Foundation

/// Any JSON value. The type of a `json` field, and the wire form of every generated type.
public indirect enum Json: Sendable, Hashable {
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([Json])
    case object(JsonObject)

    /// The value as one of its cases, `nil` when it is another one.
    public var boolValue: Bool? {
        if case .bool(let value) = self { return value }
        return nil
    }

    public var numberValue: Double? {
        if case .number(let value) = self { return value }
        return nil
    }

    public var stringValue: String? {
        if case .string(let value) = self { return value }
        return nil
    }

    public var arrayValue: [Json]? {
        if case .array(let value) = self { return value }
        return nil
    }

    public var objectValue: JsonObject? {
        if case .object(let value) = self { return value }
        return nil
    }

    /// The member `name` of an object, `nil` for anything else.
    public subscript(name: String) -> Json? {
        objectValue?[name]
    }

    /// Parses JSON text (RFC 8259).
    ///
    /// - Throws: `JsonError` when the text is not one JSON value. The error holds a position and
    ///   never a piece of the text.
    public static func parse(_ text: String) throws -> Json {
        var parser = JsonParser(Array(text.utf8))
        return try parser.document()
    }

    /// The canonical text (RFC 8785): no white space, members sorted by UTF-16 code units, numbers
    /// in the ECMAScript form.
    public var canonicalText: String {
        var out = ""
        JsonWriter.write(self, to: &out)
        return out
    }
}

extension Json: ExpressibleByNilLiteral, ExpressibleByBooleanLiteral, ExpressibleByIntegerLiteral,
    ExpressibleByFloatLiteral, ExpressibleByStringLiteral, ExpressibleByArrayLiteral,
    ExpressibleByDictionaryLiteral
{
    public init(nilLiteral: ()) { self = .null }
    public init(booleanLiteral value: Bool) { self = .bool(value) }
    public init(integerLiteral value: Int64) { self = .number(Double(value)) }
    public init(floatLiteral value: Double) { self = .number(value) }
    public init(stringLiteral value: String) { self = .string(value) }
    public init(arrayLiteral elements: Json...) { self = .array(elements) }

    public init(dictionaryLiteral elements: (String, Json)...) {
        var object = JsonObject()
        for (name, value) in elements { object[name] = value }
        self = .object(object)
    }
}

/// The members of a JSON object. Names are compared code unit by code unit, as every other
/// target does; a Swift dictionary would treat two spellings of `é` as one name. Iteration is in
/// the canonical order of RFC 8785.
public struct JsonObject: Sendable, Hashable, Sequence {
    struct Name: Sendable, Hashable {
        let text: String

        static func == (a: Name, b: Name) -> Bool { Text.equal(a.text, b.text) }

        func hash(into hasher: inout Hasher) {
            for unit in text.utf8 { hasher.combine(unit) }
        }
    }

    private var members: [Name: Json] = [:]

    public init() {}

    public var count: Int { members.count }
    public var isEmpty: Bool { members.isEmpty }

    /// The names in canonical order.
    public var names: [String] {
        members.keys.map(\.text).sorted { $0.utf16.lexicographicallyPrecedes($1.utf16) }
    }

    public subscript(name: String) -> Json? {
        get { members[Name(text: name)] }
        set { members[Name(text: name)] = newValue }
    }

    public func makeIterator() -> AnyIterator<(name: String, value: Json)> {
        var names = self.names.makeIterator()
        return AnyIterator {
            guard let name = names.next(), let value = self[name] else { return nil }
            return (name, value)
        }
    }
}

/// Text compared by code points, without the canonical equivalence of `String.==`.
enum Text {
    static func equal(_ a: String, _ b: String) -> Bool { a.utf8.elementsEqual(b.utf8) }

    static func hasPrefix(_ text: String, _ prefix: String) -> Bool { text.utf8.starts(with: prefix.utf8) }

    static func hasSuffix(_ text: String, _ suffix: String) -> Bool {
        text.utf8.reversed().starts(with: suffix.utf8.reversed())
    }

    static func contains(_ text: String, _ part: String) -> Bool {
        let units = Array(text.utf8)
        let wanted = Array(part.utf8)
        if wanted.isEmpty { return true }
        if wanted.count > units.count { return false }
        return (0...(units.count - wanted.count)).contains { start in
            units[start..<(start + wanted.count)].elementsEqual(wanted)
        }
    }

    /// The number of Unicode code points, the meaning of `@length` and `len`.
    static func length(_ text: String) -> Int { text.unicodeScalars.count }

    static func isDigits(_ text: some StringProtocol) -> Bool {
        !text.isEmpty && text.utf8.allSatisfy { $0 >= 48 && $0 <= 57 }
    }
}
