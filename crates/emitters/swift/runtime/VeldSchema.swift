import Foundation

/// A problem with one value: where it is, a code and a message for people.
public struct Issue: Sendable, Hashable {
    /// The path of the value, such as `body.items[2].sku`.
    public let path: String
    /// `required`, `min`, `max_length`, `pattern`, `rule`, ...
    public let code: String
    public let message: String

    public init(path: String, code: String, message: String) {
        self.path = path
        self.code = code
        self.message = message
    }
}

/// The shape of a contract type with its constraints and rules. Generated code builds it; it is
/// what `validate()` and `check()` read.
public struct VeldSchema: Sendable {
    indirect enum Kind: Sendable {
        case scalar(Scalar)
        case enumeration([String])
        case list(VeldSchema)
        case map(VeldSchema)
        case page(VeldSchema)
        case object([Field], RuleSet)
        case union(String, [Arm])
        case reference(@Sendable () -> VeldSchema)
    }

    enum Scalar: String, Sendable {
        case string, int, long, float, decimal, bool, date, datetime, time, uuid, bytes, json
    }

    struct Field: Sendable {
        let wire: String
        let schema: VeldSchema
        var isOptional = false
        var fallback: Json?
        /// Set by the server: `@readonly` and `@tenant` fields are not in a request.
        var isServerSet = false
        var isDerived = false

        init(
            _ wire: String, _ schema: VeldSchema, optional: Bool = false, default fallback: Json? = nil,
            serverSet: Bool = false, derived: Bool = false
        ) {
            self.wire = wire
            self.schema = schema
            isOptional = optional
            self.fallback = fallback
            isServerSet = serverSet
            isDerived = derived
        }
    }

    struct Arm: Sendable {
        let label: String
        let schema: VeldSchema

        init(_ label: String, _ schema: VeldSchema) {
            self.label = label
            self.schema = schema
        }
    }

    let kind: Kind
    private var minimum: Double?
    private var maximum: Double?
    private var minLength: Int?
    private var maxLength: Int?
    private var pattern: String?
    private var format: String?

    init(_ kind: Kind) {
        self.kind = kind
    }

    static let string = VeldSchema(.scalar(.string))
    static let int = VeldSchema(.scalar(.int))
    static let long = VeldSchema(.scalar(.long))
    static let float = VeldSchema(.scalar(.float))
    static let decimal = VeldSchema(.scalar(.decimal))
    static let bool = VeldSchema(.scalar(.bool))
    static let date = VeldSchema(.scalar(.date))
    static let datetime = VeldSchema(.scalar(.datetime))
    static let time = VeldSchema(.scalar(.time))
    static let uuid = VeldSchema(.scalar(.uuid))
    static let bytes = VeldSchema(.scalar(.bytes))
    static let json = VeldSchema(.scalar(.json))

    static func enumeration(_ values: [String]) -> VeldSchema { VeldSchema(.enumeration(values)) }
    static func list(_ item: VeldSchema) -> VeldSchema { VeldSchema(.list(item)) }
    static func map(_ item: VeldSchema) -> VeldSchema { VeldSchema(.map(item)) }
    static func page(_ item: VeldSchema) -> VeldSchema { VeldSchema(.page(item)) }

    static func object(_ fields: [Field], rules: RuleSet = RuleSet()) -> VeldSchema {
        VeldSchema(.object(fields, rules))
    }

    static func union(_ discriminator: String, _ arms: [Arm]) -> VeldSchema {
        VeldSchema(.union(discriminator, arms))
    }

    /// The schema of another declaration, looked up when it is needed: declarations may be
    /// recursive.
    static func of<T: VeldValue>(_ type: T.Type) -> VeldSchema {
        VeldSchema(.reference { type.schema })
    }

    private func with(_ change: (inout VeldSchema) -> Void) -> VeldSchema {
        var copy = self
        change(&copy)
        return copy
    }

    func min(_ value: Double) -> VeldSchema { with { $0.minimum = value } }
    func max(_ value: Double) -> VeldSchema { with { $0.maximum = value } }
    func minLength(_ value: Int) -> VeldSchema { with { $0.minLength = value } }
    func maxLength(_ value: Int) -> VeldSchema { with { $0.maxLength = value } }
    func pattern(_ value: String) -> VeldSchema { with { $0.pattern = value } }
    func format(_ value: String) -> VeldSchema { with { $0.format = value } }

    var resolved: VeldSchema {
        var schema = self
        while case .reference(let target) = schema.kind { schema = target() }
        return schema
    }

    /// The arm of a union that a value belongs to, by its discriminator.
    static func arm(_ discriminator: String, _ arms: [Arm], of value: Json) -> Arm? {
        guard let label = value[discriminator]?.stringValue else { return nil }
        return arms.first { Text.equal($0.label, label) }
    }
}

// MARK: - Validation

extension VeldSchema {
    /// Appends the problems of a value of a request. The codes and messages are the server's.
    func validate(_ value: Json, _ path: String, _ issues: inout [Issue]) {
        let schema = resolved
        switch schema.kind {
        case .scalar(let scalar):
            guard scalar.accepts(value) else {
                issues.append(Issue(path: path, code: "type", message: "must be a valid \(scalar.rawValue)"))
                return
            }
            // A `json` value has no constraints, and its text is not a string of the contract.
            schema.checkBounds(value, path, &issues)
        case .enumeration(let values):
            if let text = value.stringValue, values.contains(where: { Text.equal($0, text) }) { return }
            issues.append(
                Issue(path: path, code: "enum", message: "must be one of \(values.joined(separator: ", "))"))
        case .list(let item):
            schema.validateList(value, item, path, &issues)
        case .map(let item):
            guard let object = value.objectValue else { return issues.append(.notAnObject(path)) }
            schema.checkBounds(value, path, &issues)
            for (name, member) in object { item.validate(member, path + "." + name, &issues) }
        case .page(let item):
            VeldSchema.pageFields(item).validateObject(value, path, &issues)
        case .object(let fields, _):
            fields.validateObject(value, path, &issues)
        case .union(let discriminator, let arms):
            guard let arm = VeldSchema.arm(discriminator, arms, of: value) else {
                let labels = arms.map(\.label).joined(separator: ", ")
                issues.append(
                    Issue(
                        path: path + "." + discriminator, code: "discriminator",
                        message: "must be one of \(labels)"))
                return
            }
            arm.schema.validate(value, path, &issues)
        case .reference:
            break
        }
    }

    private static func pageFields(_ item: VeldSchema) -> [Field] {
        [Field("items", .list(item)), Field("total", .long), Field("page", .int), Field("size", .int)]
    }

    private func validateList(_ value: Json, _ item: VeldSchema, _ path: String, _ issues: inout [Issue]) {
        guard let items = value.arrayValue else {
            issues.append(Issue(path: path, code: "type", message: "must be an array"))
            return
        }
        checkBounds(value, path, &issues)
        for (index, element) in items.enumerated() { item.validate(element, "\(path)[\(index)]", &issues) }
    }

    private func checkBounds(_ value: Json, _ path: String, _ issues: inout [Issue]) {
        if case .number(let number) = value {
            if let minimum, number < minimum {
                issues.append(
                    Issue(path: path, code: "min", message: "must be at least \(JsonWriter.number(minimum))"))
            }
            if let maximum, number > maximum {
                issues.append(
                    Issue(path: path, code: "max", message: "must be at most \(JsonWriter.number(maximum))"))
            }
            return
        }
        guard let length = value.length else { return }
        if let minLength, length < minLength {
            issues.append(
                Issue(path: path, code: "min_length", message: "length must be at least \(minLength)"))
        }
        if let maxLength, length > maxLength {
            issues.append(
                Issue(path: path, code: "max_length", message: "length must be at most \(maxLength)"))
        }
        guard let text = value.stringValue else { return }
        if let pattern, !Patterns.matches(pattern, text) {
            issues.append(Issue(path: path, code: "pattern", message: "must match \(pattern)"))
        }
        if let format, !Formats.accepts(format, text) {
            issues.append(Issue(path: path, code: "format", message: "must be a valid \(format)"))
        }
    }
}

extension [VeldSchema.Field] {
    fileprivate func validateObject(_ value: Json, _ path: String, _ issues: inout [Issue]) {
        guard let object = value.objectValue else { return issues.append(.notAnObject(path)) }
        // Derived fields are computed, so nothing the caller did can be wrong with them.
        for field in self where !field.isDerived {
            let at = path + "." + field.wire
            if let member = object[field.wire] {
                field.schema.validate(member, at, &issues)
            } else if !field.isOptional && field.fallback == nil && !field.isServerSet {
                issues.append(Issue(path: at, code: "required", message: "is required"))
            }
        }
    }
}

extension Issue {
    fileprivate static func notAnObject(_ path: String) -> Issue {
        Issue(path: path, code: "type", message: "must be an object")
    }
}

extension Json {
    /// What `@length` counts: code points, items or members.
    fileprivate var length: Int? {
        switch self {
        case .string(let text): return Text.length(text)
        case .array(let items): return items.count
        case .object(let object): return object.count
        case .null, .bool, .number: return nil
        }
    }
}

extension VeldSchema.Scalar {
    fileprivate func accepts(_ value: Json) -> Bool {
        let text = value.stringValue
        switch self {
        case .string: return text != nil
        case .int: return value.numberValue.flatMap { Int32(exactly: $0) } != nil
        case .long: return text.flatMap(Scalars.long) != nil
        case .float: return value.numberValue?.isFinite == true
        case .decimal: return text.flatMap { VeldDecimal($0) } != nil
        case .bool: return value.boolValue != nil
        case .date: return text.flatMap { VeldDate($0) } != nil
        case .datetime: return text.flatMap { VeldInstant($0) } != nil
        case .time: return text.flatMap { VeldTime($0) } != nil
        case .uuid: return text.flatMap { UUID(uuidString: $0) } != nil
        case .bytes: return text.flatMap { Data(base64Encoded: $0) } != nil
        case .json: return true
        }
    }
}

/// The checks of `@format`.
enum Formats {
    private static let email = #"^[^\s@]+@[^\s@.]+(\.[^\s@.]+)+$"#
    private static let uri = #"^[A-Za-z][A-Za-z0-9+.-]*:\S*$"#
    private static let hostLabel = "^[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?$"

    static func accepts(_ format: String, _ text: String) -> Bool {
        switch format {
        case "email": return Patterns.matches(email, text)
        case "uri": return Patterns.matches(uri, text)
        case "hostname": return isHostname(text)
        case "ipv4": return isIPv4(text)
        case "ipv6": return isIPv6(text)
        default: return true
        }
    }

    private static func isHostname(_ text: String) -> Bool {
        (1...253).contains(Text.length(text))
            && text.split(separator: ".", omittingEmptySubsequences: false)
                .allSatisfy { Patterns.matches(hostLabel, String($0)) }
    }

    private static func isIPv4(_ text: String) -> Bool {
        let parts = text.split(separator: ".", omittingEmptySubsequences: false)
        return parts.count == 4
            && parts.allSatisfy { part in
                guard Text.isDigits(part), part.count <= 3, let number = Int(part) else { return false }
                return number <= 255 && (part.count == 1 || part.first != "0")
            }
    }

    private static func isIPv6(_ text: String) -> Bool {
        let halves = text.components(separatedBy: "::")
        guard halves.count <= 2 else { return false }
        let groups = halves.filter { !$0.isEmpty }.flatMap { $0.components(separatedBy: ":") }
        var count = 0
        for (index, group) in groups.enumerated() {
            if index == groups.count - 1 && group.contains(".") {
                if !isIPv4(group) { return false }
                count += 2
            } else if (1...4).contains(group.utf8.count) && group.allSatisfy(\.isHexDigit) && group.utf8.count == group.count {
                count += 1
            } else {
                return false
            }
        }
        return halves.count == 2 ? count <= 7 : count == 8
    }
}
