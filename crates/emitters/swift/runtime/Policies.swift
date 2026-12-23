import Foundation

/// What a policy of the contract says. The server decides; this is for the interface of an app.
public struct PolicyVerdict: Sendable, Hashable {
    public let permitted: Bool
    /// Why not: the message of the first `forbid` that is true.
    public let message: String?
    /// The key of the message in the message catalogs.
    public let messageKey: String?

    init(permitted: Bool, message: String? = nil, messageKey: String? = nil) {
        self.permitted = permitted
        self.message = message
        self.messageKey = messageKey
    }
}

/// Collects the clauses of a policy. A clause that cannot be evaluated fails closed: a `permit`
/// does not count and a `forbid` does.
struct PolicyDecision {
    private let flags: ((String) -> Bool)?
    private var isPermitted = false
    private var denial: PolicyVerdict?

    init(_ flags: ((String) -> Bool)?) {
        self.flags = flags
    }

    /// Without answers about flags, a flagged `forbid` counts and a flagged `permit` does not.
    private func isOn(_ flag: String?, without answer: Bool) -> Bool {
        guard let flag else { return true }
        return flags?(flag) ?? answer
    }

    mutating func permit(flag: String? = nil, _ holds: () throws -> Bool) {
        if !isPermitted && isOn(flag, without: false) { isPermitted = (try? holds()) ?? false }
    }

    mutating func forbid(
        _ message: String? = nil, key: String? = nil, flag: String? = nil, _ holds: () throws -> Bool
    ) {
        if denial == nil && isOn(flag, without: true) && (try? holds()) ?? true {
            denial = PolicyVerdict(permitted: false, message: message, messageKey: key)
        }
    }

    var verdict: PolicyVerdict { denial ?? PolicyVerdict(permitted: isPermitted) }
}

/// The checks of a `can...` function.
enum Guards {
    /// Whether all checks hold. One that cannot be evaluated does not.
    static func hold(_ checks: () throws -> Bool) -> Bool { (try? checks()) ?? false }

    /// Whether one of the edges starts at `state`. A flagged edge is there only while its flag is
    /// on, and without an answer it is not.
    static func isSource(
        _ state: String, _ edges: KeyValuePairs<String, String?>, _ flags: ((String) -> Bool)?
    ) -> Bool {
        edges.contains { source, flag in
            guard Text.equal(source, state) else { return false }
            guard let flag else { return true }
            return flags?(flag) ?? false
        }
    }
}
