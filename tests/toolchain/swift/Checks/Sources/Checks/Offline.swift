import Contracts
import Foundation

/// Rules, drafts, states, policies and catalogs, without a network.
func checkOffline(_ cases: String) throws {
    try checkDrafts()
    try checkStates()
    try checkPolicies()
    try checkCatalogs(cases)
}

private func instant(_ text: String) throws -> VeldInstant {
    guard let value = VeldInstant(text) else { throw Failure(text) }
    return value
}

private func checkDrafts() throws {
    var draft = AppAPI.Booking.Draft(guests: 3)
    try expectEqual(draft.check(), [])
    try expectEqual(draft.derive().nights, 6)
    try expectEqual(draft.derive().status, .pending)
    draft.start = try instant("2026-01-02T00:00:00Z")
    draft.end = try instant("2026-01-01T00:00:00Z")
    let found = draft.check()
    try expectEqual(found.map(\.message), ["A booking must end after it starts"])
    try expectEqual(found.map(\.fields), [["end", "start"]])
    // An overflow leaves the computed field out.
    draft.guests = Int32.max
    try expect(draft.derive().nights == nil, "no value")
    try expectEqual(draft.check().map(\.error), ["overflow", nil])
    try expectEqual(try AppAPI.Booking.Draft.decode(draft.json()), draft)

    let booking = try sample(.pending)
    try expectEqual(booking.check(), [])
    try expectEqual(booking.check(flags: { $0 == "shortStays" }).count, 1)
    try expectEqual(AppAPI.Booking.Input(booking).guest, booking.guest)
}

private func sample(_ status: AppAPI.Status, guests: Int32 = 2) throws -> AppAPI.Booking {
    guard let price = VeldDecimal("10.00") else { throw Failure("a decimal") }
    return AppAPI.Booking(
        id: UUID(), guest: "Ada", start: try instant("2026-01-01T00:00:00Z"), end: try instant("2026-02-01T00:00:00Z"),
        guests: guests, price: price, nights: guests * 2, status: status, revision: 1)
}

private func checkStates() throws {
    try expectEqual(AppAPI.Status.pending.nextStates, [.paid, .cancelled])
    try expectEqual(AppAPI.Status.paid.nextStates, [.cancelled])
    try expect(AppAPI.Status.cancelled.isFinal && !AppAPI.Status.paid.isFinal, "the end")
    try expect(!AppAPI.Status.cancelled.canTransition(to: .paid), "no way back")
    try expectEqual(
        AppAPI.Status.timedMoves, [.init(from: .pending, to: .cancelled, milliseconds: 86_400_000)])
}

private func checkPolicies() throws {
    let staff = AppAPI.User(id: UUID(), roles: ["staff"], suspended: false)
    let beta = AppAPI.User(id: UUID(), roles: ["beta"], suspended: false)
    let suspended = AppAPI.User(id: UUID(), roles: ["staff"], suspended: true)
    let booking = try sample(.paid)
    try expect(AppAPI.manage(user: staff, booking: booking, limit: 2).permitted, "staff")
    try expect(!AppAPI.manage(user: staff, booking: booking, limit: 1).permitted, "too many guests")
    try expect(!AppAPI.manage(user: beta, booking: booking, limit: 9).permitted, "a flagged permit without its flag")
    try expect(AppAPI.manage(user: beta, booking: booking, limit: 9, flags: { _ in true }).permitted, "and with it")
    let denied = AppAPI.manage(user: suspended, booking: booking, limit: 9)
    try expectEqual(denied.message, "A suspended account cannot manage bookings")
    try expectEqual(denied.messageKey, "app/Manage.forbid1")

    func can(_ user: AppAPI.User, _ booking: AppAPI.Booking, _ seats: Int32, _ on: Bool) -> Bool {
        AppDeskClient.canRefund(booking: booking, user: user, seats: seats, flags: { _ in on })
    }
    try expect(can(staff, booking, 1, true), "a refund")
    try expect(!can(staff, booking, 1, false), "the move is behind a flag")
    try expect(!AppDeskClient.canRefund(booking: booking, user: staff, seats: 1), "no answer is no")
    try expect(!can(staff, booking, 0, true), "the policy takes a computed argument")
    try expect(!can(staff, booking, Int32.max, true), "what cannot be computed is no")
    try expect(!can(staff, try sample(.pending), 1, true), "a state without the move")
    try expect(!can(suspended, booking, 1, true), "a forbid")
}

/// `tests/wire/messages/cases.json`, with catalogs of the keys it names.
private func checkCatalogs(_ path: String) throws {
    let cases = try Json.parse(readText(path))
    var catalogs: [String: [String: String]] = ["ar": [:], "pt-br": [:]]
    for row in cases["messages"]?.arrayValue ?? [] {
        if let language = row["language"]?.stringValue, let key = row["key"]?.stringValue {
            catalogs[language]?[key] = row["text"]?.stringValue
        }
    }
    let headers = cases["headers"]?.arrayValue ?? []
    try expect(headers.count > 20, "the table was found")
    for row in headers {
        let header = row["header"]?.stringValue
        try expectEqual(Catalogs.language(for: header, in: catalogs), row["language"]?.stringValue, header ?? "none")
    }
    for row in cases["messages"]?.arrayValue ?? [] {
        let language = Catalogs.language(for: row["header"]?.stringValue, in: catalogs)
        let violation = Violation(
            rule: "r", path: "$", fields: [], message: row["default"]?.stringValue ?? "",
            messageKey: row["key"]?.stringValue)
        try expectEqual(
            Catalogs.text(of: violation, in: catalogs, language: language), row["text"]?.stringValue ?? "",
            row["note"]?.stringValue ?? "")
    }
    try expectEqual(AppAPI.messages["ar"]?["app/Manage.forbid1"], "الحساب موقوف")
}
