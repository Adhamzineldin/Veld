import Foundation

/// Text that is not valid JSON.
public struct JsonError: Error, Sendable, Hashable, CustomStringConvertible {
    /// What is wrong. It never repeats the text.
    public let message: String
    /// The position in the text, in UTF-8 bytes.
    public let offset: Int

    public var description: String { "\(message) at byte \(offset)" }
}

/// A strict RFC 8259 parser. `JSONSerialization` is not used because it neither keeps member
/// names exact nor behaves the same on every platform.
struct JsonParser {
    private static let maxDepth = 512

    private let bytes: [UInt8]
    private var at = 0
    private var depth = 0

    init(_ bytes: [UInt8]) {
        self.bytes = bytes
    }

    mutating func document() throws -> Json {
        let value = try value()
        skipSpace()
        if at < bytes.count { throw fail("unexpected text after the JSON value") }
        return value
    }

    /// Whether the text ended before the value did: more of it may complete the value.
    var isAtEnd: Bool { at >= bytes.count }

    private func fail(_ message: String) -> JsonError { JsonError(message: message, offset: at) }

    private var current: UInt8? { at < bytes.count ? bytes[at] : nil }

    private mutating func skipSpace() {
        while let c = current, c == 0x20 || c == 0x0A || c == 0x0D || c == 0x09 { at += 1 }
    }

    private mutating func value() throws -> Json {
        skipSpace()
        switch current {
        case nil: throw fail("unexpected end of the JSON text")
        case UInt8(ascii: "{"): return try nested { try $0.object() }
        case UInt8(ascii: "["): return try nested { try $0.array() }
        case UInt8(ascii: "\""): return .string(try string())
        case UInt8(ascii: "t"): return try word("true", .bool(true))
        case UInt8(ascii: "f"): return try word("false", .bool(false))
        case UInt8(ascii: "n"): return try word("null", .null)
        default: return try number()
        }
    }

    private mutating func nested(_ body: (inout JsonParser) throws -> Json) throws -> Json {
        depth += 1
        if depth > Self.maxDepth { throw fail("the JSON value is nested too deeply") }
        at += 1
        let value = try body(&self)
        depth -= 1
        return value
    }

    private mutating func word(_ word: String, _ value: Json) throws -> Json {
        for unit in word.utf8 {
            if current != unit { throw fail("unexpected character") }
            at += 1
        }
        return value
    }

    private mutating func take(_ unit: UInt8) -> Bool {
        skipSpace()
        if current != unit { return false }
        at += 1
        return true
    }

    private mutating func object() throws -> Json {
        var object = JsonObject()
        if take(UInt8(ascii: "}")) { return .object(object) }
        repeat {
            skipSpace()
            if current != UInt8(ascii: "\"") { throw fail("expected a member name") }
            let name = try string()
            if !take(UInt8(ascii: ":")) { throw fail("expected `:`") }
            object[name] = try value()
        } while take(UInt8(ascii: ","))
        if !take(UInt8(ascii: "}")) { throw fail("expected `,` or `}`") }
        return .object(object)
    }

    private mutating func array() throws -> Json {
        var items: [Json] = []
        if take(UInt8(ascii: "]")) { return .array(items) }
        repeat {
            items.append(try value())
        } while take(UInt8(ascii: ","))
        if !take(UInt8(ascii: "]")) { throw fail("expected `,` or `]`") }
        return .array(items)
    }

    private mutating func digits() throws {
        let start = at
        while let c = current, c >= 48 && c <= 57 { at += 1 }
        if at == start { throw fail("expected a digit") }
    }

    private mutating func number() throws -> Json {
        let start = at
        if current == UInt8(ascii: "-") { at += 1 }
        if current == UInt8(ascii: "0") { at += 1 } else { try digits() }
        if current == UInt8(ascii: ".") {
            at += 1
            try digits()
        }
        if current == UInt8(ascii: "e") || current == UInt8(ascii: "E") {
            at += 1
            if current == UInt8(ascii: "+") || current == UInt8(ascii: "-") { at += 1 }
            try digits()
        }
        guard let value = Double(String(decoding: bytes[start..<at], as: UTF8.self)), value.isFinite else {
            throw fail("a number is out of range")
        }
        return .number(value)
    }

    private mutating func string() throws -> String {
        at += 1
        var out: [UInt8] = []
        while let c = current {
            at += 1
            switch c {
            case UInt8(ascii: "\""):
                return String(decoding: out, as: UTF8.self)
            case UInt8(ascii: "\\"):
                try escape(into: &out)
            case 0..<0x20:
                throw fail("a control character in a string")
            default:
                out.append(c)
            }
        }
        throw fail("unexpected end of the JSON text")
    }

    private mutating func escape(into out: inout [UInt8]) throws {
        guard let c = current else { throw fail("unexpected end of the JSON text") }
        at += 1
        switch c {
        case UInt8(ascii: "\""), UInt8(ascii: "\\"), UInt8(ascii: "/"): out.append(c)
        case UInt8(ascii: "b"): out.append(0x08)
        case UInt8(ascii: "f"): out.append(0x0C)
        case UInt8(ascii: "n"): out.append(0x0A)
        case UInt8(ascii: "r"): out.append(0x0D)
        case UInt8(ascii: "t"): out.append(0x09)
        case UInt8(ascii: "u"): out.append(contentsOf: String(try escapedScalar()).utf8)
        default: throw fail("an unknown escape")
        }
    }

    /// The code point of a `\u` escape and, for a pair of surrogates, of the one after it. A
    /// surrogate without its partner has no place in a Swift string: it becomes U+FFFD.
    private mutating func escapedScalar() throws -> Unicode.Scalar {
        let replacement: Unicode.Scalar = "\u{FFFD}"
        let first = try hex4()
        guard (0xD800..<0xDC00).contains(first) else { return Unicode.Scalar(first) ?? replacement }
        guard at + 1 < bytes.count, bytes[at] == UInt8(ascii: "\\"), bytes[at + 1] == UInt8(ascii: "u") else {
            return replacement
        }
        let mark = at
        at += 2
        let second = try hex4()
        guard (0xDC00..<0xE000).contains(second) else {
            at = mark
            return replacement
        }
        return Unicode.Scalar(0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00)) ?? replacement
    }

    private mutating func hex4() throws -> UInt32 {
        var value: UInt32 = 0
        for _ in 0..<4 {
            guard let c = current, let digit = Character(Unicode.Scalar(c)).hexDigitValue else {
                throw fail("expected a hexadecimal digit")
            }
            value = value << 4 + UInt32(digit)
            at += 1
        }
        return value
    }
}

/// The RFC 8785 writer.
enum JsonWriter {
    static func write(_ value: Json, to out: inout String) {
        switch value {
        case .null: out += "null"
        case .bool(let value): out += value ? "true" : "false"
        case .number(let value): out += number(value)
        case .string(let value): string(value, to: &out)
        case .array(let items):
            out += "["
            for (index, item) in items.enumerated() {
                if index > 0 { out += "," }
                write(item, to: &out)
            }
            out += "]"
        case .object(let object):
            out += "{"
            for (index, member) in object.enumerated() {
                if index > 0 { out += "," }
                string(member.name, to: &out)
                out += ":"
                write(member.value, to: &out)
            }
            out += "}"
        }
    }

    private static func string(_ value: String, to out: inout String) {
        out += "\""
        for scalar in value.unicodeScalars {
            switch scalar {
            case "\"": out += "\\\""
            case "\\": out += "\\\\"
            case "\u{08}": out += "\\b"
            case "\u{0C}": out += "\\f"
            case "\n": out += "\\n"
            case "\r": out += "\\r"
            case "\t": out += "\\t"
            case "\u{00}"..<"\u{20}":
                let hex = String(scalar.value, radix: 16)
                out += "\\u" + String(repeating: "0", count: 4 - hex.count) + hex
            default: out.unicodeScalars.append(scalar)
            }
        }
        out += "\""
    }

    /// The ECMAScript text of a number (`Number.prototype.toString`). JSON has no NaN and no
    /// infinity; like `JSON.stringify`, they are written as `null`, and validation refuses them.
    static func number(_ value: Double) -> String {
        if !value.isFinite { return "null" }
        if value == 0 { return "0" }
        // Swift prints the shortest digits that read back to the same number, as ECMAScript asks;
        // only the layout differs.
        let (digits, point) = shortest(value.magnitude)
        let sign = value < 0 ? "-" : ""
        let count = digits.count
        if count <= point && point <= 21 {
            return sign + digits + String(repeating: "0", count: point - count)
        }
        if point > 0 && point <= 21 {
            return sign + digits.prefix(point) + "." + digits.dropFirst(point)
        }
        if point > -6 && point <= 0 {
            return sign + "0." + String(repeating: "0", count: -point) + digits
        }
        let exponent = point - 1
        let mantissa = count == 1 ? digits : digits.prefix(1) + "." + digits.dropFirst()
        return sign + mantissa + "e" + (exponent < 0 ? "-" : "+") + String(exponent.magnitude)
    }

    /// The significant digits of a positive number and the position of its decimal point:
    /// `0.<digits> * 10^point`.
    private static func shortest(_ value: Double) -> (digits: String, point: Int) {
        let parts = value.description.split(separator: "e")
        let exponent = parts.count > 1 ? Int(parts[1]) ?? 0 : 0
        let mantissa = parts[0].split(separator: ".", omittingEmptySubsequences: false)
        let whole = String(mantissa[0])
        let fraction = mantissa.count > 1 ? String(mantissa[1]) : ""
        let all = whole + fraction
        let leading = all.prefix { $0 == "0" }.count
        var digits = String(all.dropFirst(leading))
        while digits.hasSuffix("0") { digits.removeLast() }
        return (digits, whole.count + exponent - leading)
    }
}
