import Foundation
import Vectors

/// One model of `tests/rules/core` in its forms. `VectorModels.swift` lists them; the Rust test
/// writes it.
struct VectorModel {
    let full: any VeldValue.Type
    var input: (any VeldInput.Type)?
    var draft: (any VeldDraft.Type)?
}

/// Prints one JSON line per case of a vector file: the violations and the computed values. The Rust
/// test compares them.
func printVectors(_ group: String, _ path: String) throws {
    for vector in try Json.parse(readText(path))["cases"]?.arrayValue ?? [] {
        var line: JsonObject = ["name": vector["name"] ?? .null]
        do {
            let (violations, computed) = try run(group, vector)
            line["violations"] = .array(violations.map(wire))
            line["computed"] = .object(computed)
        } catch {
            line["error"] = .string("\(error)")
        }
        print(Json.object(line).canonicalText)
    }
}

private func run(_ group: String, _ vector: Json) throws -> ([Violation], JsonObject) {
    guard let model = vectorModels["\(group)/\(vector["type"]?.stringValue ?? "")"] else {
        throw Failure("no model of this name")
    }
    let value = vector["value"] ?? .null
    let on = vector["flags"]?.arrayValue?.compactMap(\.stringValue) ?? []
    let isFailing = vector["provider"] == "failed"
    let flags: (String) -> Bool = { isFailing || on.contains($0) }
    var computed = JsonObject()
    if let paths = vector["computed"]?.objectValue {
        guard let draft = model.draft else { throw Failure("no draft to compute with") }
        let done = try derived(draft, value)
        for (path, _) in paths { computed[path] = member(done, path) }
    }
    let violations: [Violation]
    if vector["partial"] == true {
        violations = try model.draft.map { try checkDraft($0, value) } ?? []
    } else if vector["request"] == true, let input = model.input {
        violations = try checkInput(input, value, flags)
    } else {
        violations = try checkAny(model, value, flags)
    }
    return (violations, computed)
}

/// Checks a complete value. A server never leaves out a derived field, but the vectors do: such a
/// value has its fields computed as a draft, and one with a malformed derived field, which only the
/// form of a request ignores, as an input.
private func checkAny(_ model: VectorModel, _ value: Json, _ flags: (String) -> Bool) throws -> [Violation] {
    do {
        return try checkFull(model.full, value, flags)
    } catch let error as VeldTransportError {
        guard let draft = model.draft, let input = model.input else { throw error }
        return try (try? checkDraft(draft, value)) ?? checkInput(input, value, flags)
    }
}

private func derived<D: VeldDraft>(_ type: D.Type, _ value: Json) throws -> Json {
    try D.decode(value).derive().json()
}

private func checkDraft<D: VeldDraft>(_ type: D.Type, _ value: Json) throws -> [Violation] {
    try D.decode(value).check()
}

private func checkInput<I: VeldInput>(_ type: I.Type, _ value: Json, _ flags: (String) -> Bool) throws -> [Violation] {
    try withoutActuallyEscaping(flags) { try I.decode(value).check(flags: $0) }
}

private func checkFull<V: VeldValue>(_ type: V.Type, _ value: Json, _ flags: (String) -> Bool) throws -> [Violation] {
    try withoutActuallyEscaping(flags) { try V.decode(value).check(flags: $0) }
}

private func wire(_ violation: Violation) -> Json {
    var object: JsonObject = [
        "rule": .string(violation.rule), "path": .string(violation.path), "message": .string(violation.message),
    ]
    object["fields"] = .array(violation.fields.map { .string($0) })
    object["error"] = violation.error.map { .string($0) }
    return .object(object)
}

/// The value at `$.items[1].line`, `null` when there is none.
private func member(_ root: Json, _ path: String) -> Json {
    var value = root
    for step in path.dropFirst().split(whereSeparator: { ".[]".contains($0) }) {
        guard let next = Int(step).map({ value.arrayValue?[$0] }) ?? value[String(step)] else { return .null }
        value = next
    }
    return value
}
