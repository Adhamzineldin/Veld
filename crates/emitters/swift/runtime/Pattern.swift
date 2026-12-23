import Foundation

/// The regular expressions of `@pattern` and `matches`: the ECMAScript subset of the Veld language.
/// `NSRegularExpression` reads `\d`, `\w`, `\s` and `$` differently, so a value could pass here
/// and fail on the server. A match may start anywhere unless the pattern is anchored.
struct Pattern: Sendable {
    private indirect enum Node: Sendable {
        case scalar(Unicode.Scalar)
        case any
        case oneOf([Item], negated: Bool)
        case start
        case end
        case boundary(Bool)
        case sequence([Node])
        case choice([Node])
        case times(Node, min: Int, max: Int, greedy: Bool)
    }

    private enum Item: Sendable {
        case range(Unicode.Scalar, Unicode.Scalar)
        case digit(Bool)
        case word(Bool)
        case space(Bool)

        func holds(_ c: Unicode.Scalar) -> Bool {
            switch self {
            case .range(let low, let high): return low <= c && c <= high
            case .digit(let wanted): return ("0"..."9").contains(c) == wanted
            case .word(let wanted): return Pattern.isWord(c) == wanted
            case .space(let wanted): return Pattern.isSpace(c) == wanted
            }
        }
    }

    private let root: Node

    /// `nil` for syntax outside the subset. The compiler refuses such a pattern (`E0603`).
    init?(_ source: String) {
        var parser = Parser(Array(source.unicodeScalars))
        guard let root = parser.choice(), parser.isAtEnd else { return nil }
        self.root = root
    }

    /// Whether the pattern matches anywhere in the text.
    func matches(_ text: String) -> Bool {
        let scalars = Array(text.unicodeScalars)
        return (0...scalars.count).contains { start in
            Self.run(root, scalars, start) { _ in true }
        }
    }

    private static func isWord(_ c: Unicode.Scalar) -> Bool {
        ("a"..."z").contains(c) || ("A"..."Z").contains(c) || ("0"..."9").contains(c) || c == "_"
    }

    private static func isSpace(_ c: Unicode.Scalar) -> Bool {
        switch c {
        case "\t", "\n", "\u{0B}", "\u{0C}", "\r", " ", "\u{A0}", "\u{1680}", "\u{2000}"..."\u{200A}",
            "\u{2028}", "\u{2029}", "\u{202F}", "\u{205F}", "\u{3000}", "\u{FEFF}":
            return true
        default: return false
        }
    }

    private static func isLineEnd(_ c: Unicode.Scalar) -> Bool {
        c == "\n" || c == "\r" || c == "\u{2028}" || c == "\u{2029}"
    }

    /// Backtracking: `next` is asked whether the rest of the pattern matches from a position.
    private static func run(_ node: Node, _ s: [Unicode.Scalar], _ i: Int, _ next: (Int) -> Bool) -> Bool {
        switch node {
        case .scalar(let c): return i < s.count && s[i] == c && next(i + 1)
        case .any: return i < s.count && !isLineEnd(s[i]) && next(i + 1)
        case .oneOf(let items, let negated):
            return i < s.count && items.contains { $0.holds(s[i]) } != negated && next(i + 1)
        case .start: return i == 0 && next(i)
        case .end: return i == s.count && next(i)
        case .boundary(let wanted):
            let before = i > 0 && isWord(s[i - 1])
            let after = i < s.count && isWord(s[i])
            return (before != after) == wanted && next(i)
        case .sequence(let nodes): return sequence(nodes[...], s, i, next)
        case .choice(let nodes): return nodes.contains { run($0, s, i, next) }
        case .times(let inner, let min, let max, let greedy):
            return times(Repeat(inner: inner, min: min, max: max, greedy: greedy), s, i, 0, next)
        }
    }

    private static func sequence(
        _ nodes: ArraySlice<Node>, _ s: [Unicode.Scalar], _ i: Int, _ next: (Int) -> Bool
    ) -> Bool {
        guard let first = nodes.first else { return next(i) }
        return run(first, s, i) { sequence(nodes.dropFirst(), s, $0, next) }
    }

    private struct Repeat {
        let inner: Node
        let min: Int
        let max: Int
        let greedy: Bool
    }

    private static func times(
        _ node: Repeat, _ s: [Unicode.Scalar], _ i: Int, _ count: Int, _ next: (Int) -> Bool
    ) -> Bool {
        func more() -> Bool {
            count < node.max
                && run(node.inner, s, i) { j in
                    // A round that matched nothing cannot make progress.
                    (j != i || count < node.min) && times(node, s, j, count + 1, next)
                }
        }
        if count < node.min { return more() }
        return node.greedy ? more() || next(i) : next(i) || more()
    }

    private struct Parser {
        private let source: [Unicode.Scalar]
        private var at = 0

        init(_ source: [Unicode.Scalar]) {
            self.source = source
        }

        var isAtEnd: Bool { at >= source.count }

        private var current: Unicode.Scalar? { at < source.count ? source[at] : nil }

        private mutating func take() -> Unicode.Scalar? {
            defer { at += 1 }
            return current
        }

        private mutating func take(_ c: Unicode.Scalar) -> Bool {
            if current != c { return false }
            at += 1
            return true
        }

        mutating func choice() -> Node? {
            var arms: [Node] = []
            repeat {
                guard let arm = sequence() else { return nil }
                arms.append(arm)
            } while take("|")
            return arms.count == 1 ? arms[0] : .choice(arms)
        }

        private mutating func sequence() -> Node? {
            var nodes: [Node] = []
            while let c = current, c != "|", c != ")" {
                guard let atom = atom(), let node = repeated(atom) else { return nil }
                nodes.append(node)
            }
            return .sequence(nodes)
        }

        private mutating func number() -> Int? {
            var digits = ""
            while let c = current, ("0"..."9").contains(c) {
                digits.unicodeScalars.append(c)
                at += 1
            }
            return Int(digits)
        }

        private mutating func repeated(_ atom: Node) -> Node? {
            let bounds: (Int, Int)
            switch current {
            case "*": bounds = (0, Int.max)
            case "+": bounds = (1, Int.max)
            case "?": bounds = (0, 1)
            case "{":
                let mark = at
                at += 1
                guard let low = number() else {
                    at = mark
                    return atom
                }
                var high = low
                if take(",") {
                    if current == "}" {
                        high = Int.max
                    } else if let limit = number() {
                        high = limit
                    } else {
                        return nil
                    }
                }
                guard current == "}" else { return nil }
                bounds = (low, high)
            default: return atom
            }
            at += 1
            return .times(atom, min: bounds.0, max: bounds.1, greedy: !take("?"))
        }

        private mutating func atom() -> Node? {
            guard let c = take() else { return nil }
            switch c {
            case ".": return .any
            case "^": return .start
            case "$": return .end
            case "(":
                if take("?") && !take(":") { return nil }
                guard let inner = choice(), take(")") else { return nil }
                return inner
            case "[": return oneOf()
            case "\\": return escape()
            case "*", "+", "?": return nil
            default: return .scalar(c)
            }
        }

        private static func item(_ c: Unicode.Scalar) -> Item? {
            switch c {
            case "d", "D": return .digit(c == "d")
            case "w", "W": return .word(c == "w")
            case "s", "S": return .space(c == "s")
            default: return nil
            }
        }

        private static func literal(_ c: Unicode.Scalar) -> Unicode.Scalar? {
            switch c {
            case "n": return "\n"
            case "r": return "\r"
            case "t": return "\t"
            case "f": return "\u{0C}"
            case "v": return "\u{0B}"
            default: return Pattern.isWord(c) && c != "_" ? nil : c
            }
        }

        private mutating func escape() -> Node? {
            guard let c = take() else { return nil }
            if c == "b" || c == "B" { return .boundary(c == "b") }
            if let item = Self.item(c) { return .oneOf([item], negated: false) }
            return Self.literal(c).map { .scalar($0) }
        }

        private mutating func oneOf() -> Node? {
            let negated = take("^")
            var items: [Item] = []
            while true {
                guard let c = take() else { return nil }
                if c == "]" { return .oneOf(items, negated: negated) }
                var low = c
                if c == "\\" {
                    guard let escaped = take() else { return nil }
                    if let item = Self.item(escaped) {
                        items.append(item)
                        continue
                    }
                    guard let literal = escaped == "b" ? "\u{08}" : Self.literal(escaped) else { return nil }
                    low = literal
                }
                guard current == "-", at + 1 < source.count, source[at + 1] != "]" else {
                    items.append(.range(low, low))
                    continue
                }
                at += 1
                guard var high = take() else { return nil }
                if high == "\\" {
                    guard let literal = take().flatMap(Self.literal) else { return nil }
                    high = literal
                }
                guard low <= high else { return nil }
                items.append(.range(low, high))
            }
        }
    }
}

/// The compiled patterns of the contract.
enum Patterns {
    private static let compiled = Locked<[String: Pattern?]>([:])

    static func matches(_ source: String, _ text: String) -> Bool {
        let pattern = compiled.withLock { known in
            if let pattern = known[source] { return pattern }
            let pattern = Pattern(source)
            known[source] = .some(pattern)
            return pattern
        }
        return pattern?.matches(text) ?? false
    }
}
