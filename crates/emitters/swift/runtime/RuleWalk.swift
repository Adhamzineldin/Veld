import Foundation

/// How a value is checked: a value in full, one that is sent in a request, or a draft that may
/// lack anything.
struct RuleCheck {
    /// Rules on fields the server sets are skipped.
    var isRequest = false
    /// The state of the feature flags. Without it a rule behind a flag is not checked.
    var flags: ((String) -> Bool)?

    /// The violations of a value and everything in it, in the order the server reports them.
    func run(_ schema: VeldSchema, _ value: Json, _ path: String) -> [Violation] {
        var found: [Violation] = []
        let complete = schema.computed(value, path, &found)
        walk(schema, complete, path, &found)
        return found
    }

    private func walk(_ schema: VeldSchema, _ value: Json, _ path: String, _ found: inout [Violation]) {
        switch schema.resolved.kind {
        case .scalar, .enumeration, .reference:
            break
        case .list(let item):
            for (index, element) in (value.arrayValue ?? []).enumerated() {
                walk(item, element, "\(path)[\(index)]", &found)
            }
        case .map(let item):
            for (name, member) in value.objectValue ?? JsonObject() { walk(item, member, path + "." + name, &found) }
        case .page(let item):
            if let items = value["items"] { walk(.list(item), items, path + ".items", &found) }
        case .union(let discriminator, let arms):
            if let arm = VeldSchema.arm(discriminator, arms, of: value) { walk(arm.schema, value, path, &found) }
        case .object(let fields, let rules):
            guard let object = value.objectValue else { return }
            for rule in rules.rules { check(rule, RuleObject(object), path, &found) }
            for field in fields {
                if let member = object[field.wire] { walk(field.schema, member, path + "." + field.wire, &found) }
            }
        }
    }

    private func check(_ rule: RuleSet.Rule, _ value: RuleObject, _ path: String, _ found: inout [Violation]) {
        if isRequest && rule.readsServerFields { return }
        if let flag = rule.flag, flags?(flag) != true { return }
        do {
            if try rule.holds(value) { return }
            found.append(Violation(rule: rule.id, path: path, fields: rule.reads, message: rule.message))
        } catch let error as RuleError {
            found.append(
                Violation(
                    rule: rule.id, path: path, fields: rule.reads,
                    message: "rule \(rule.name) could not be evaluated", error: error.rawValue))
        } catch {
            // The rule read a field that is absent, so it says nothing about this value.
        }
    }
}

extension VeldSchema {
    /// The value with its defaults filled in and its derived fields computed, the innermost first.
    /// A derived value that is already there is replaced; one that cannot be computed is left out.
    func computed(_ value: Json, _ path: String, _ found: inout [Violation]) -> Json {
        switch resolved.kind {
        case .scalar, .enumeration, .reference:
            return value
        case .list(let item):
            guard let items = value.arrayValue else { return value }
            return .array(items.enumerated().map { item.computed($1, "\(path)[\($0)]", &found) })
        case .map(let item):
            guard var object = value.objectValue else { return value }
            for (name, member) in object { object[name] = item.computed(member, path + "." + name, &found) }
            return .object(object)
        case .page(let item):
            guard var object = value.objectValue, let items = object["items"] else { return value }
            object["items"] = VeldSchema.list(item).computed(items, path + ".items", &found)
            return .object(object)
        case .union(let discriminator, let arms):
            guard let arm = VeldSchema.arm(discriminator, arms, of: value), let label = value[discriminator],
                var object = arm.schema.computed(value, path, &found).objectValue
            else { return value }
            object[discriminator] = label
            return .object(object)
        case .object(let fields, let rules):
            guard var object = value.objectValue else { return value }
            for field in fields {
                if field.isDerived {
                    object[field.wire] = nil
                } else if let member = object[field.wire] ?? field.fallback {
                    object[field.wire] = field.schema.computed(member, path + "." + field.wire, &found)
                }
            }
            for derived in rules.derived { derived.apply(to: &object, path, &found) }
            return .object(object)
        }
    }
}

extension RuleSet.Derived {
    fileprivate func apply(to object: inout JsonObject, _ path: String, _ found: inout [Violation]) {
        do {
            object[wire] = try compute(RuleObject(object))
        } catch let error as RuleError {
            found.append(
                Violation(
                    rule: id, path: path, fields: reads, message: "field \(name) could not be computed",
                    error: error.rawValue))
        } catch {
            // It reads a field that is absent, so it is absent too.
        }
    }
}

/// A value of a request body: the type without the fields the server sets or computes.
public protocol VeldInput: VeldValue {}

/// A value that is still being filled in, such as a form: every field may be missing.
public protocol VeldDraft: Sendable, Hashable {
    static var schema: VeldSchema { get }
    static func read(_ reader: VeldReader) throws -> Self
    static func write(_ value: Self) -> Json
}

extension VeldValue {
    /// The rules of the contract that the value breaks, with the messages the server would send.
    /// Rules that only the server can check, and audited ones, are not among them.
    ///
    /// - Parameter flags: the state of a feature flag by its name. Without it the rules behind a
    ///   flag are skipped.
    public func check(flags: ((String) -> Bool)? = nil) -> [Violation] {
        RuleCheck(flags: flags).run(Self.schema, json(), "$")
    }
}

extension VeldInput {
    /// The rules of the contract that the value breaks in a request, with the messages the server
    /// would send. Rules on fields the server sets are skipped.
    public func check(flags: ((String) -> Bool)? = nil) -> [Violation] {
        RuleCheck(isRequest: true, flags: flags).run(Self.schema, json(), "$")
    }
}

extension VeldDraft {
    /// Reads a draft from its wire form, such as one the app stored.
    public static func decode(_ json: Json) throws -> Self { try read(VeldReader(json)) }

    /// The wire form of what is filled in.
    public func json() -> Json { Self.write(self) }

    /// The rules that the filled-in part breaks. A rule that needs a missing field is skipped.
    public func check() -> [Violation] {
        RuleCheck().run(Self.schema, Self.write(self), "$")
    }

    /// The draft with its defaults filled in and its derived fields computed from what is there.
    public func derive() -> Self {
        var found: [Violation] = []
        let complete = Self.schema.computed(Self.write(self), "$", &found)
        return (try? Self.read(VeldReader(complete))) ?? self
    }
}
