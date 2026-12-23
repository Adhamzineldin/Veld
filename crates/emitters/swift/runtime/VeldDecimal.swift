import Foundation

/// An exact decimal number. The text is kept as it was written, because `1.50` and `1.5` are the
/// same number but not the same canonical bytes. `==`, `<` and the arithmetic work on the number.
public struct VeldDecimal: Sendable, Hashable, Comparable, CustomStringConvertible {
    /// The text on the wire.
    public let text: String

    /// `nil` when the text is not `-?digits[.digits]`.
    public init?(_ text: String) {
        let unsigned = text.hasPrefix("-") ? text.dropFirst() : text[...]
        let parts = unsigned.split(separator: ".", omittingEmptySubsequences: false)
        guard (1...2).contains(parts.count), parts.allSatisfy({ Text.isDigits($0) }) else { return nil }
        self.text = text
    }

    /// Text the generator or the arithmetic wrote, which is known to be valid.
    @usableFromInline
    init(known text: String) {
        self.text = text
    }

    public init(_ value: Int64) {
        self.text = String(value)
    }

    /// The value of a Foundation `Decimal`; `nil` for its NaN.
    public init?(_ value: Decimal) {
        if value.isNaN { return nil }
        self.init(value.description)
    }

    /// The value as a Foundation `Decimal`, which keeps 38 digits at most.
    public var decimal: Decimal { Decimal(string: text, locale: Locale(identifier: "en_US_POSIX")) ?? .nan }

    public var description: String { text }

    public static func == (a: VeldDecimal, b: VeldDecimal) -> Bool { compare(a, b) == 0 }

    public static func < (a: VeldDecimal, b: VeldDecimal) -> Bool { compare(a, b) < 0 }

    public func hash(into hasher: inout Hasher) {
        hasher.combine(Digits(text).normal)
    }

    public static func + (a: VeldDecimal, b: VeldDecimal) -> VeldDecimal {
        sum(Digits(a.text), Digits(b.text))
    }

    public static func - (a: VeldDecimal, b: VeldDecimal) -> VeldDecimal {
        var right = Digits(b.text)
        right.negative.toggle()
        return sum(Digits(a.text), right)
    }

    public static func * (a: VeldDecimal, b: VeldDecimal) -> VeldDecimal {
        let left = Digits(a.text)
        let right = Digits(b.text)
        var product = [Int](repeating: 0, count: left.units.count + right.units.count)
        for (i, x) in left.units.enumerated() {
            for (j, y) in right.units.enumerated() { product[i + j] += x * y }
        }
        return Digits(
            negative: left.negative != right.negative, units: Digits.carried(product),
            scale: left.scale + right.scale
        ).value
    }

    public static prefix func - (a: VeldDecimal) -> VeldDecimal {
        var digits = Digits(a.text)
        digits.negative.toggle()
        return digits.value
    }

    private static func compare(_ a: VeldDecimal, _ b: VeldDecimal) -> Int {
        let (left, right) = Digits.aligned(Digits(a.text), Digits(b.text))
        let order = Digits.compare(left.units, right.units)
        if left.isZero && right.isZero { return 0 }
        if left.isZero { return right.negative ? 1 : -1 }
        if right.isZero { return left.negative ? -1 : 1 }
        if left.negative != right.negative { return left.negative ? -1 : 1 }
        return left.negative ? -order : order
    }

    private static func sum(_ a: Digits, _ b: Digits) -> VeldDecimal {
        let (left, right) = Digits.aligned(a, b)
        if left.negative == right.negative {
            let units = zip(left.units, right.units).map { $0 + $1 }
            return Digits(negative: left.negative, units: Digits.carried(units), scale: left.scale).value
        }
        let leftIsLarger = Digits.compare(left.units, right.units) >= 0
        let (large, small) = leftIsLarger ? (left, right) : (right, left)
        let units = zip(large.units, small.units).map { $0 - $1 }
        return Digits(negative: large.negative, units: Digits.carried(units), scale: left.scale).value
    }

    /// A decimal as its digits, the least significant first, with `scale` of them after the point.
    private struct Digits {
        var negative: Bool
        var units: [Int]
        var scale: Int

        init(negative: Bool, units: [Int], scale: Int) {
            self.negative = negative
            self.units = units
            self.scale = scale
        }

        init(_ text: String) {
            negative = text.hasPrefix("-")
            scale = 0
            units = []
            for unit in text.utf8.reversed() {
                if unit == UInt8(ascii: ".") {
                    scale = units.count
                } else if unit != UInt8(ascii: "-") {
                    units.append(Int(unit) - 48)
                }
            }
        }

        var isZero: Bool { units.allSatisfy { $0 == 0 } }

        /// One text per number, whatever its zeros.
        var normal: String {
            if isZero { return "0" }
            var digits = self
            while digits.scale > 0 && digits.units.first == 0 {
                digits.units.removeFirst()
                digits.scale -= 1
            }
            return digits.value.text
        }

        var value: VeldDecimal {
            var digits = units
            while digits.count > scale + 1 && digits.last == 0 { digits.removeLast() }
            while digits.count <= scale { digits.append(0) }
            var text = negative && !isZero ? "-" : ""
            for (index, unit) in digits.enumerated().reversed() {
                text += String(unit)
                if index == scale && scale > 0 { text += "." }
            }
            return VeldDecimal(known: text)
        }

        /// Two numbers with the same scale and the same number of digits.
        static func aligned(_ a: Digits, _ b: Digits) -> (Digits, Digits) {
            let scale = max(a.scale, b.scale)
            var left = a
            var right = b
            left.units.insert(contentsOf: repeatElement(0, count: scale - a.scale), at: 0)
            right.units.insert(contentsOf: repeatElement(0, count: scale - b.scale), at: 0)
            left.scale = scale
            right.scale = scale
            let count = max(left.units.count, right.units.count)
            left.units.append(contentsOf: repeatElement(0, count: count - left.units.count))
            right.units.append(contentsOf: repeatElement(0, count: count - right.units.count))
            return (left, right)
        }

        /// -1, 0 or 1 for two magnitudes of the same length.
        static func compare(_ a: [Int], _ b: [Int]) -> Int {
            for (x, y) in zip(a.reversed(), b.reversed()) where x != y { return x < y ? -1 : 1 }
            return 0
        }

        /// The digits after carrying (or borrowing) what is outside `0...9`.
        static func carried(_ units: [Int]) -> [Int] {
            var out: [Int] = []
            var carry = 0
            for unit in units {
                let total = unit + carry
                let digit = ((total % 10) + 10) % 10
                out.append(digit)
                carry = (total - digit) / 10
            }
            while carry > 0 {
                out.append(carry % 10)
                carry /= 10
            }
            return out
        }
    }
}
