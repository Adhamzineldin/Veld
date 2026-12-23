import Foundation

/// A calendar date (`2026-03-01`).
public struct VeldDate: Sendable, Hashable, Comparable, CustomStringConvertible {
    public let year: Int
    public let month: Int
    public let day: Int

    /// `nil` when there is no such date between the years 0 and 9999.
    public init?(year: Int, month: Int, day: Int) {
        guard (0...9999).contains(year), (1...12).contains(month),
            day >= 1, day <= Calendar8601.days(inMonth: month, of: year)
        else { return nil }
        self.year = year
        self.month = month
        self.day = day
    }

    /// `nil` when the text is not `YYYY-MM-DD`.
    public init?(_ text: String) {
        let units = Array(text.utf8)
        guard units.count == 10, units[4] == UInt8(ascii: "-"), units[7] == UInt8(ascii: "-"),
            let year = Calendar8601.number(units[0..<4]), let month = Calendar8601.number(units[5..<7]),
            let day = Calendar8601.number(units[8..<10])
        else { return nil }
        self.init(year: year, month: month, day: day)
    }

    /// The date of a Foundation `Date` in UTC; `nil` outside the years 0 to 9999.
    public init?(_ date: Date) {
        self.init(epochDays: Int64((date.timeIntervalSince1970 / 86_400).rounded(.down)))
    }

    init?(epochDays: Int64) {
        guard Calendar8601.isInRange(epochDays) else { return nil }
        (year, month, day) = Calendar8601.civil(epochDays)
    }

    /// The date of a moment that is known to be in range.
    fileprivate init(seconds: Int64) {
        (year, month, day) = Calendar8601.civil(Calendar8601.floorDivide(seconds, 86_400))
    }

    /// The text on the wire.
    public var text: String {
        Calendar8601.pad(year, 4) + "-" + Calendar8601.pad(month, 2) + "-" + Calendar8601.pad(day, 2)
    }

    /// Midnight UTC of the day.
    public var date: Date { Date(timeIntervalSince1970: Double(epochDays) * 86_400) }

    /// Days since 1970-01-01.
    public var epochDays: Int64 { Calendar8601.epochDays(year, month, day) }

    public var description: String { text }

    public static func < (a: VeldDate, b: VeldDate) -> Bool { a.epochDays < b.epochDays }
}

/// A time of day without a zone (`09:30:00`). The text is kept as it was written.
public struct VeldTime: Sendable, Hashable, Comparable, CustomStringConvertible {
    /// The text on the wire.
    public let text: String
    private let seconds: Int64
    private let fraction: String

    /// `nil` when the text is not `HH:MM:SS[.fff]`.
    public init?(_ text: String) {
        guard let (seconds, fraction) = Calendar8601.time(Array(text.utf8)) else { return nil }
        self.init(seconds: seconds, text: text, fraction: fraction)
    }

    fileprivate init(seconds: Int64, text: String, fraction: String) {
        self.text = text
        self.seconds = Calendar8601.remainder(seconds, 86_400)
        self.fraction = fraction
    }

    /// Milliseconds since midnight; digits below the millisecond are dropped.
    public var millisecondsOfDay: Int64 { seconds * 1000 + Calendar8601.milliseconds(fraction) }

    public var description: String { text }

    public static func == (a: VeldTime, b: VeldTime) -> Bool {
        a.seconds == b.seconds && a.fraction == b.fraction
    }

    public static func < (a: VeldTime, b: VeldTime) -> Bool { (a.seconds, a.fraction) < (b.seconds, b.fraction) }

    public func hash(into hasher: inout Hasher) {
        hasher.combine(seconds)
        hasher.combine(fraction)
    }
}

/// A moment in time, with every digit of its fraction. Any offset is read; the text is UTC.
public struct VeldInstant: Sendable, Hashable, Comparable, CustomStringConvertible {
    private let seconds: Int64
    /// The digits after the point without trailing zeros.
    private let fraction: String

    /// `nil` when the text is not an RFC 3339 date-time with an offset.
    public init?(_ text: String) {
        let units = Array(text.utf8)
        guard units.count > 19, units[10] == UInt8(ascii: "T"),
            let day = VeldDate(String(decoding: units[0..<10], as: UTF8.self))
        else { return nil }
        let zone = units.last == UInt8(ascii: "Z") ? units.count - 1 : units.count - 6
        guard zone >= 19, let offset = Calendar8601.offset(units[zone...]),
            let (time, fraction) = Calendar8601.time(Array(units[11..<zone]))
        else { return nil }
        self.init(seconds: day.epochDays * 86_400 + time - offset, fraction: fraction)
    }

    private init?(seconds: Int64, fraction: String) {
        guard Calendar8601.isInRange(Calendar8601.floorDivide(seconds, 86_400)) else { return nil }
        self.seconds = seconds
        self.fraction = fraction
    }

    /// The moment `milliseconds` after 1970-01-01T00:00:00Z; `nil` outside the years 0 to 9999.
    public init?(epochMilliseconds milliseconds: Int64) {
        let seconds = Calendar8601.floorDivide(milliseconds, 1000)
        self.init(
            seconds: seconds, fraction: Calendar8601.trim(Calendar8601.pad(Int(milliseconds - seconds * 1000), 3)))
    }

    /// A Foundation `Date`, rounded to the millisecond; `nil` outside the years 0 to 9999.
    public init?(_ date: Date) {
        let milliseconds = (date.timeIntervalSince1970 * 1000).rounded()
        guard milliseconds.magnitude < 1e15 else { return nil }
        self.init(epochMilliseconds: Int64(milliseconds))
    }

    /// The clock of the device, to the millisecond.
    public static func now() -> VeldInstant {
        VeldInstant(Date()) ?? .epoch
    }

    private init() {
        seconds = 0
        fraction = ""
    }

    /// 1970-01-01T00:00:00Z.
    public static let epoch = VeldInstant()

    /// The date in UTC.
    public var day: VeldDate { VeldDate(seconds: seconds) }

    /// The time of day in UTC.
    public var time: VeldTime {
        let time = Calendar8601.clock(Calendar8601.remainder(seconds, 86_400))
        return VeldTime(seconds: seconds, text: time + (fraction.isEmpty ? "" : "." + fraction), fraction: fraction)
    }

    /// The text on the wire: UTC, `Z`, no trailing zeros in the fraction.
    public var text: String {
        day.text + "T" + time.text + "Z"
    }

    /// The moment as a Foundation `Date`, which keeps about a microsecond.
    public var date: Date {
        Date(timeIntervalSince1970: Double(seconds) + (Double("0." + (fraction.isEmpty ? "0" : fraction)) ?? 0))
    }

    /// Milliseconds since 1970-01-01T00:00:00Z; digits below the millisecond are dropped.
    public var epochMilliseconds: Int64 { seconds * 1000 + Calendar8601.milliseconds(fraction) }

    public var description: String { text }

    public static func < (a: VeldInstant, b: VeldInstant) -> Bool {
        (a.seconds, a.fraction) < (b.seconds, b.fraction)
    }
}

/// Calendar arithmetic of the proleptic Gregorian calendar, the same on every platform.
enum Calendar8601 {
    static func floorDivide(_ a: Int64, _ b: Int64) -> Int64 {
        let quotient = a / b
        return a % b < 0 ? quotient - 1 : quotient
    }

    static func remainder(_ a: Int64, _ b: Int64) -> Int64 { a - floorDivide(a, b) * b }

    /// `HH:MM:SS` of a second of the day.
    static func clock(_ second: Int64) -> String {
        let second = Int(second)
        return [second / 3600, second / 60 % 60, second % 60].map { pad($0, 2) }.joined(separator: ":")
    }

    static func pad(_ value: Int, _ width: Int) -> String {
        let text = String(value)
        return String(repeating: "0", count: max(0, width - text.count)) + text
    }

    static func number(_ units: ArraySlice<UInt8>) -> Int? {
        var value = 0
        for unit in units {
            guard unit >= 48, unit <= 57 else { return nil }
            value = value * 10 + Int(unit) - 48
        }
        return value
    }

    static func days(inMonth month: Int, of year: Int) -> Int {
        switch month {
        case 2: return year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) ? 29 : 28
        case 4, 6, 9, 11: return 30
        default: return 31
        }
    }

    /// Days since 1970-01-01 of a date with a year that is not negative.
    static func epochDays(_ year: Int, _ month: Int, _ day: Int) -> Int64 {
        // The year starts in March, so the leap day is the last one. 400 years are added to stay
        // positive.
        let y = Int64(month <= 2 ? year - 1 : year) + 400
        let m = Int64((month + 9) % 12)
        let dayOfYear = (153 * m + 2) / 5 + Int64(day) - 1
        return y * 365 + y / 4 - y / 100 + y / 400 + dayOfYear - 719_468 - 146_097
    }

    /// Whether a day is in the years 0 to 9999, which is what four digits can write.
    static func isInRange(_ days: Int64) -> Bool { days >= -719_528 && days <= 2_932_896 }

    /// The date `days` after 1970-01-01.
    static func civil(_ days: Int64) -> (Int, Int, Int) {
        let shifted = days + 719_468 + 146_097
        let era = shifted / 146_097
        let dayOfEra = shifted % 146_097
        let yearOfEra = (dayOfEra - dayOfEra / 1460 + dayOfEra / 36_524 - dayOfEra / 146_096) / 365
        let dayOfYear = dayOfEra - (365 * yearOfEra + yearOfEra / 4 - yearOfEra / 100)
        let m = (5 * dayOfYear + 2) / 153
        let day = Int(dayOfYear - (153 * m + 2) / 5 + 1)
        let month = Int(m < 10 ? m + 3 : m - 9)
        let year = Int(yearOfEra + era * 400 - 400) + (month <= 2 ? 1 : 0)
        return (year, month, day)
    }

    static func trim(_ fraction: String) -> String {
        var digits = fraction[...]
        while digits.last == "0" { digits.removeLast() }
        return String(digits)
    }

    /// The first three digits of a fraction, as milliseconds.
    static func milliseconds(_ fraction: String) -> Int64 {
        let digits = String(fraction.prefix(3))
        return Int64(digits + String(repeating: "0", count: 3 - digits.count)) ?? 0
    }

    /// `HH:MM:SS[.fff]` as seconds of the day and the digits of the fraction without trailing zeros.
    static func time(_ units: [UInt8]) -> (Int64, String)? {
        guard units.count >= 8, units[2] == UInt8(ascii: ":"), units[5] == UInt8(ascii: ":"),
            let hour = number(units[0..<2]), let minute = number(units[3..<5]), let second = number(units[6..<8]),
            hour < 24, minute < 60, second < 60
        else { return nil }
        let seconds = Int64(hour * 3600 + minute * 60 + second)
        if units.count == 8 { return (seconds, "") }
        let fraction = String(decoding: units[9...], as: UTF8.self)
        guard units[8] == UInt8(ascii: "."), Text.isDigits(fraction) else { return nil }
        return (seconds, trim(fraction))
    }

    /// The seconds of `Z`, `+HH:MM` or `-HH:MM`.
    static func offset(_ units: ArraySlice<UInt8>) -> Int64? {
        let zone = Array(units)
        if zone == [UInt8(ascii: "Z")] { return 0 }
        guard zone.count == 6, zone[0] == UInt8(ascii: "+") || zone[0] == UInt8(ascii: "-"),
            zone[3] == UInt8(ascii: ":"), let hour = number(zone[1..<3]), let minute = number(zone[4..<6]),
            hour < 24, minute < 60
        else { return nil }
        let seconds = Int64(hour * 3600 + minute * 60)
        return zone[0] == UInt8(ascii: "-") ? -seconds : seconds
    }
}

// The defaults of the contract. The generator checked their text, so the fallbacks are never used.

extension VeldDate {
    @usableFromInline
    init(known text: String) {
        self = VeldDate(text) ?? VeldInstant.epoch.day
    }
}

extension VeldTime {
    @usableFromInline
    init(known text: String) {
        self = VeldTime(text) ?? VeldInstant.epoch.time
    }
}

extension VeldInstant {
    @usableFromInline
    init(known text: String) {
        self = VeldInstant(text) ?? .epoch
    }
}

extension UUID {
    @usableFromInline
    init(known text: String) {
        self = UUID(uuidString: text) ?? UUID(uuid: (0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0))
    }
}
