import Foundation
import Orders

func checkValues() throws {
    try checkNumbers()
    try checkDecimals()
    try checkTimes()
    try checkJson()
    try checkModels()
    try checkHazards()
}

private func checkNumbers() throws {
    let cases: [(Double, String)] = [
        (0, "0"), (-0.0, "0"), (1, "1"), (-1.5, "-1.5"), (1e21, "1e+21"), (1e20, "100000000000000000000"),
        (0.000001, "0.000001"), (1e-7, "1e-7"), (123_456_789_012_345_683_968, "123456789012345680000"),
        (.leastNonzeroMagnitude, "5e-324"), (1.7976931348623157e308, "1.7976931348623157e+308"), (0.1 + 0.2, "0.30000000000000004"),
        (9_007_199_254_740_992, "9007199254740992"), (4.35, "4.35"), (100, "100"), (1.5e-9, "1.5e-9"),
    ]
    for (value, text) in cases {
        try expectEqual(Json.number(value).canonicalText, text)
        try expectEqual(try Json.parse(text), .number(value))
    }
}

private func decimal(_ text: String) throws -> VeldDecimal {
    guard let value = VeldDecimal(text) else { throw Failure("\(text) is a decimal") }
    return value
}

private func checkDecimals() throws {
    for bad in ["", "-", "1.", ".5", "1e3", "+1", " 1", "1,5", "٣"] {
        try expect(VeldDecimal(bad) == nil, "`\(bad)` is no decimal")
    }
    let a = try decimal("1.50")
    try expectEqual(a, try decimal("1.5"))
    try expectEqual(a.hashValue, try decimal("01.500").hashValue)
    try expectEqual(a.text, "1.50")
    try expect(try decimal("-2") < decimal("-1.99"), "order of negative numbers")
    try expect(try decimal("9.99") < decimal("10"), "order by value")
    try expect(try decimal("-0") == decimal("0.00"), "zero has no sign")
    try expectEqual((a + a).text, "3.00")
    try expectEqual((try decimal("0.1") + decimal("0.2")).text, "0.3")
    try expectEqual((try decimal("1") - decimal("1.001")).text, "-0.001")
    try expectEqual((try decimal("999999999999999999999.99") + decimal("0.01")).text, "1000000000000000000000.00")
    try expectEqual((try decimal("-1.5") * decimal("2.25")).text, "-3.375")
    try expectEqual((-a).text, "-1.50")
    try expectEqual(a.decimal, Decimal(string: "1.5"))
}

private func checkTimes() throws {
    let instants = [
        ("2024-05-01T12:00:00+02:00", "2024-05-01T10:00:00Z", 1_714_557_600_000),
        ("2024-05-01T12:00:00.123456789Z", "2024-05-01T12:00:00.123456789Z", 1_714_564_800_123),
        ("2024-01-01T00:30:00.500+01:00", "2023-12-31T23:30:00.5Z", 1_704_065_400_500),
        ("1969-12-31T23:59:59.999Z", "1969-12-31T23:59:59.999Z", -1),
        ("0001-01-01T00:00:00Z", "0001-01-01T00:00:00Z", -62_135_596_800_000),
        ("9999-12-31T23:59:59Z", "9999-12-31T23:59:59Z", 253_402_300_799_000),
        ("2024-02-29T00:00:00.000Z", "2024-02-29T00:00:00Z", 1_709_164_800_000),
    ]
    for (text, canonical, milliseconds) in instants {
        guard let instant = VeldInstant(text) else { throw Failure("\(text) is an instant") }
        try expectEqual(instant.text, canonical)
        try expectEqual(instant.epochMilliseconds, Int64(milliseconds))
        try expectEqual(VeldInstant(canonical), instant)
    }
    let bad = [
        "2024-05-01T12:00:00", "2024-05-01 12:00:00Z", "2023-02-29T00:00:00Z", "2024-05-01T24:00:00Z",
        "2024-05-01T12:00:60Z", "2024-05-01T12:00:00.Z", "0000-01-01T00:00:00+01:00", "2024-05-01T12:00:00+0200", "x",
    ]
    for text in bad { try expect(VeldInstant(text) == nil, "\(text) is no instant") }
    // Every day of 400 years, through the civil calendar and back.
    var day = VeldDate(year: 1800, month: 1, day: 1)
    var days: Int64 = -62_091
    while let date = day, date.year < 2200 {
        if date.epochDays != days || VeldDate(date.text) != date { throw Failure("the date \(date)") }
        days += 1
        day = VeldDate(Date(timeIntervalSince1970: Double(days) * 86_400))
    }
    try expectEqual(day?.text, "2200-01-01")
    try expectEqual(VeldTime("09:30:00.120")?.millisecondsOfDay, 34_200_120)
    try expectEqual(VeldTime("09:30:00.120"), VeldTime("09:30:00.12"))
    try expect(VeldTime("24:00:00") == nil && VeldTime("9:30:00") == nil, "times that are not")
    let now = VeldInstant.now()
    try expect(abs(now.date.timeIntervalSinceNow) < 60, "now is now")
}

private func checkJson() throws {
    let bad = [
        "", "{", "[1,]", "{\"a\":1,}", "01", "1.", "\"\n\"", "tru", "1 2", "\"\\x\"", "{a:1}", "1e999", "nan",
        String(repeating: "[", count: 600),
    ]
    for text in bad {
        do {
            _ = try Json.parse(text)
            throw Failure("`\(text)` is not JSON")
        } catch let error as JsonError {
            try expect(error.offset >= 0, "a position")
        }
    }
    try expectEqual(try Json.parse(#""\ud83d\ude00 \u00e9 \/""#), "😀 é /")
    try expectEqual(try Json.parse(#""\ud83d""#), "\u{FFFD}")
    // Two spellings of one letter are two names.
    let object = try Json.parse("{\"\u{E9}\":1,\"e\u{301}\":2}")
    try expectEqual(object.objectValue?.count, 2)
    try expectEqual(object["e\u{301}"], 2)
    try expectEqual(try Json.parse(#"{"a":1,"a":2}"#), ["a": 2])
}

private func checkModels() throws {
    let id = UUID()
    let json = try Json.parse(#"{"id":"\#(id.uuidString)","email":"a@b.co","display_name":"Ada","unknown":[1]}"#)
    let user = try IamAPI.User.decode(json)
    try expectEqual(user.canonical(), #"{"display_name":"Ada","email":"a@b.co","id":"\#(id.uuidString.lowercased())"}"#)

    // What does not fit is an error that names the member and not the value.
    do {
        _ = try OrdersAPI.OrderFilter.decode(["status": "secret-value"])
        throw Failure("an unknown enum value is an error")
    } catch let error as VeldTransportError {
        try expectEqual(error.message, "`status` is not a value this client knows")
    }
    do {
        _ = try OrdersAPI.CreateOrder.decode(["customer_id": .string(id.uuidString), "items": [["sku": "A"]]])
        throw Failure("a missing member is an error")
    } catch let error as VeldTransportError {
        try expectEqual(error.message, "`items[0].quantity` is required")
    }

    // Constraints, with the messages of the server.
    let bad = OrdersAPI.CreateOrder(
        customerId: id, items: [.init(sku: "abc", quantity: 0)], note: String(repeating: "é", count: 501))
    try expectEqual(
        bad.validate().map { "\($0.path) \($0.code) \($0.message)" },
        [
            "$.items[0].sku pattern must match ^[A-Z]{3}-[0-9]+$",
            "$.items[0].quantity min must be at least 1",
            "$.note max_length length must be at most 500",
        ])
}
