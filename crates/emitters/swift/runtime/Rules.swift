import Foundation

/// Why a rule could not be evaluated (`spec/rules.md` section 3.7).
enum RuleError: String, Error {
    case overflow
    case divisionByZero = "division_by_zero"
    case nonFinite = "non_finite"
}

/// A rule read a field that is not there: a field of a draft, one the server sets, or a derived
/// field that could not be computed. The rule is skipped.
struct AbsentField: Error {}

/// The rules and the derived fields of one declaration.
struct RuleSet: Sendable {
    struct Derived: Sendable {
        let id: String
        let name: String
        let wire: String
        let reads: [String]
        let compute: @Sendable (RuleObject) throws -> Json

        init(
            _ id: String, _ name: String, wire: String, reads: [String],
            compute: @escaping @Sendable (RuleObject) throws -> Json
        ) {
            self.id = id
            self.name = name
            self.wire = wire
            self.reads = reads
            self.compute = compute
        }
    }

    struct Rule: Sendable {
        let id: String
        let name: String
        let reads: [String]
        let message: String
        /// The rule reads a field the server sets, so it is not checked on a request.
        let readsServerFields: Bool
        /// The feature flag the rule is behind.
        let flag: String?
        let holds: @Sendable (RuleObject) throws -> Bool

        init(
            _ id: String, _ name: String, reads: [String], message: String? = nil,
            readsServerFields: Bool = false, flag: String? = nil,
            holds: @escaping @Sendable (RuleObject) throws -> Bool
        ) {
            self.id = id
            self.name = name
            self.reads = reads
            self.message = message ?? "violates rule \(name)"
            self.readsServerFields = readsServerFields
            self.flag = flag
            self.holds = holds
        }
    }

    var derived: [Derived] = []
    var rules: [Rule] = []
}

/// The fields of a value as a rule reads them. Reading one that is absent throws `AbsentField`.
struct RuleObject {
    let object: JsonObject

    init(_ object: JsonObject) {
        self.object = object
    }

    init(json: Json) throws {
        guard let object = json.objectValue else { throw AbsentField() }
        self.object = object
    }

    func has(_ name: String) -> Bool { object[name] != nil }

    func value<T>(_ name: String, _ read: (Json) throws -> T) throws -> T {
        guard let json = object[name] else { throw AbsentField() }
        return try read(json)
    }

    func bool(_ name: String) throws -> Bool { try value(name, RuleValue.bool) }
    func int(_ name: String) throws -> Int32 { try value(name, RuleValue.int) }
    func long(_ name: String) throws -> Int64 { try value(name, RuleValue.long) }
    func float(_ name: String) throws -> Double { try value(name, RuleValue.float) }
    func decimal(_ name: String) throws -> VeldDecimal { try value(name, RuleValue.decimal) }
    func string(_ name: String) throws -> String { try value(name, RuleValue.string) }
    func uuid(_ name: String) throws -> UUID { try value(name, RuleValue.uuid) }
    func bytes(_ name: String) throws -> Data { try value(name, RuleValue.bytes) }
    /// Days since 1970-01-01.
    func date(_ name: String) throws -> Int64 { try value(name, RuleValue.date) }
    /// Milliseconds since midnight.
    func time(_ name: String) throws -> Int64 { try value(name, RuleValue.time) }
    /// Milliseconds since 1970-01-01T00:00:00Z.
    func datetime(_ name: String) throws -> Int64 { try value(name, RuleValue.datetime) }
    func object(_ name: String) throws -> RuleObject { try value(name, RuleValue.object) }
    func map(_ name: String) throws -> JsonObject { try value(name, RuleValue.map) }

    func enumeration<T: RawRepresentable>(_ name: String, _ type: T.Type) throws -> T where T.RawValue == String {
        try value(name, RuleValue.enumeration(type))
    }

    /// The state of a machine in wire form. A stored value may leave out a field with a default.
    func state(_ name: String, default value: String? = nil) throws -> String {
        if let value, !has(name) { return value }
        return try string(name)
    }

    func list<T>(_ name: String, _ item: (Json) throws -> T) throws -> [T] {
        guard let items = object[name]?.arrayValue else { throw AbsentField() }
        return try items.map(item)
    }
}

/// How a rule reads a value from its wire form.
enum RuleValue {
    private static func some<T>(_ value: T?) throws -> T {
        guard let value else { throw AbsentField() }
        return value
    }

    static func bool(_ json: Json) throws -> Bool { try some(json.boolValue) }
    static func int(_ json: Json) throws -> Int32 { try some(json.numberValue.flatMap { Int32(exactly: $0) }) }
    static func long(_ json: Json) throws -> Int64 { try some(json.stringValue.flatMap(Scalars.long)) }
    static func float(_ json: Json) throws -> Double { try some(json.numberValue) }
    static func decimal(_ json: Json) throws -> VeldDecimal { try some(json.stringValue.flatMap { VeldDecimal($0) }) }
    static func string(_ json: Json) throws -> String { try some(json.stringValue) }
    static func uuid(_ json: Json) throws -> UUID { try some(json.stringValue.flatMap { UUID(uuidString: $0) }) }
    static func bytes(_ json: Json) throws -> Data { try some(json.stringValue.flatMap { Data(base64Encoded: $0) }) }
    static func object(_ json: Json) throws -> RuleObject { try RuleObject(json: json) }
    static func map(_ json: Json) throws -> JsonObject { try some(json.objectValue) }
    static func json(_ json: Json) throws -> Json { json }

    static func date(_ json: Json) throws -> Int64 {
        try some(json.stringValue.flatMap { VeldDate($0) }).epochDays
    }

    static func time(_ json: Json) throws -> Int64 {
        try some(json.stringValue.flatMap { VeldTime($0) }).millisecondsOfDay
    }

    static func datetime(_ json: Json) throws -> Int64 {
        try some(json.stringValue.flatMap { VeldInstant($0) }).epochMilliseconds
    }

    /// A computed instant in wire form. One outside the years 0 to 9999 has none.
    static func writeDatetime(_ milliseconds: Int64) throws -> Json {
        guard let instant = VeldInstant(epochMilliseconds: milliseconds) else { throw RuleError.overflow }
        return .string(instant.text)
    }

    static func writeDate(_ days: Int64) throws -> Json {
        guard let date = VeldDate(epochDays: days) else { throw RuleError.overflow }
        return .string(date.text)
    }

    static func enumeration<T: RawRepresentable>(_ type: T.Type) -> (Json) throws -> T where T.RawValue == String {
        { json in try some(json.stringValue.flatMap { T(rawValue: $0) }) }
    }

    static func list<T>(_ item: @escaping (Json) throws -> T) -> (Json) throws -> [T] {
        { json in try some(json.arrayValue).map(item) }
    }
}

/// The operations of rule expressions (`spec/rules.md` section 3): integers never wrap, a float
/// result is finite, and text is compared by code points.
enum Rules {
    static let millisecondsPerDay: Int64 = 86_400_000

    private static func checked<T>(_ result: (partialValue: T, overflow: Bool)) throws -> T {
        if result.overflow { throw RuleError.overflow }
        return result.partialValue
    }

    static func add<T: FixedWidthInteger>(_ a: T, _ b: T) throws -> T { try checked(a.addingReportingOverflow(b)) }

    static func subtract<T: FixedWidthInteger>(_ a: T, _ b: T) throws -> T {
        try checked(a.subtractingReportingOverflow(b))
    }

    static func multiply<T: FixedWidthInteger>(_ a: T, _ b: T) throws -> T {
        try checked(a.multipliedReportingOverflow(by: b))
    }

    static func divide<T: FixedWidthInteger>(_ a: T, _ b: T) throws -> T {
        if b == 0 { throw RuleError.divisionByZero }
        return try checked(a.dividedReportingOverflow(by: b))
    }

    /// The remainder has the sign of the dividend; the smallest value `% -1` is 0.
    static func remainder<T: FixedWidthInteger & SignedInteger>(_ a: T, _ b: T) throws -> T {
        if b == 0 { throw RuleError.divisionByZero }
        return b == -1 ? 0 : a % b
    }

    static func negate<T: FixedWidthInteger & SignedInteger>(_ a: T) throws -> T { try subtract(0, a) }

    static func finite(_ value: Double) throws -> Double {
        if !value.isFinite { throw RuleError.nonFinite }
        return value
    }

    static func addFloat(_ a: Double, _ b: Double) throws -> Double { try finite(a + b) }
    static func subtractFloat(_ a: Double, _ b: Double) throws -> Double { try finite(a - b) }
    static func multiplyFloat(_ a: Double, _ b: Double) throws -> Double { try finite(a * b) }

    static func divideFloat(_ a: Double, _ b: Double) throws -> Double {
        if b == 0 { throw RuleError.divisionByZero }
        return try finite(a / b)
    }

    static func remainderFloat(_ a: Double, _ b: Double) throws -> Double {
        if b == 0 { throw RuleError.divisionByZero }
        return try finite(a.truncatingRemainder(dividingBy: b))
    }

    /// The difference of two dates, in milliseconds.
    static func daysBetween(_ a: Int64, _ b: Int64) throws -> Int64 {
        try multiply(subtract(a, b), millisecondsPerDay)
    }

    static func equal(_ a: String, _ b: String) -> Bool { Text.equal(a, b) }
    static func isIn(_ text: String, _ list: [String]) -> Bool { list.contains { Text.equal($0, text) } }
    static func length(_ text: String) -> Int32 { size(Text.length(text)) }
    static func size(_ count: Int) -> Int32 { Int32(clamping: count) }
    static func matches(_ text: String, _ pattern: String) -> Bool { Patterns.matches(pattern, text) }

    static func count<T>(_ list: [T], where holds: (T) throws -> Bool) rethrows -> Int32 {
        size(try list.reduce(0) { try holds($1) ? $0 + 1 : $0 })
    }

    static func sum<S, T: FixedWidthInteger>(_ list: [S], _ value: (S) throws -> T) throws -> T {
        try list.reduce(0) { try add($0, value($1)) }
    }

    static func sumFloat<S>(_ list: [S], _ value: (S) throws -> Double) throws -> Double {
        try list.reduce(0) { try addFloat($0, value($1)) }
    }

    static func sumDecimal<S>(_ list: [S], _ value: (S) throws -> VeldDecimal) rethrows -> VeldDecimal {
        try list.reduce(VeldDecimal(0)) { try $0 + value($1) }
    }
}
