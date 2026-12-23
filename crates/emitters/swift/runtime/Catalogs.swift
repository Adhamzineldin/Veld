import Foundation

/// Reads the message catalogs of the contract (`<Package>API.messages`): language, then message
/// key, then text.
///
///     let language = Catalogs.language(for: "ar-EG, fr;q=0.5", in: OrdersAPI.messages)
///     let text = Catalogs.text(of: violation, in: OrdersAPI.messages, language: language)
public enum Catalogs {
    /// The language of the catalogs that fits an `Accept-Language` header best, or `nil` when none
    /// does and the text of the contract is used. A tag matches the catalog of the same tag and
    /// then the one of its primary language; `pt` does not match `pt-br`.
    public static func language(for header: String?, in catalogs: [String: [String: String]]) -> String? {
        for tag in accepted(header ?? "") {
            let primary = tag.prefix { $0 != "-" }
            for candidate in [tag, String(primary)] where catalogs[candidate] != nil { return candidate }
        }
        return nil
    }

    /// The text of a violation in a language, or its own message when the catalog has none. The
    /// message of a rule that could not be evaluated is not translated.
    public static func text(
        of violation: Violation, in catalogs: [String: [String: String]], language: String?
    ) -> String {
        guard violation.error == nil, let key = violation.messageKey else { return violation.message }
        return text(for: key, in: catalogs, language: language) ?? violation.message
    }

    /// The text of a message key in a language, `nil` when the catalog has none.
    public static func text(
        for key: String, in catalogs: [String: [String: String]], language: String?
    ) -> String? {
        language.flatMap { catalogs[$0]?[key] }
    }

    /// The usable tags of a header in lower case, the best first.
    private static func accepted(_ header: String) -> [String] {
        var entries: [(tag: String, quality: Double)] = []
        for entry in header.split(separator: ",") {
            let parts = entry.split(separator: ";", omittingEmptySubsequences: false).map(trimmed)
            let tag = (parts.first ?? "").lowercased()
            if let quality = quality(of: parts.dropFirst()), quality > 0, isRange(tag) {
                entries.append((tag, quality))
            }
        }
        return entries.enumerated().sorted { a, b in
            if a.element.quality == b.element.quality { return a.offset < b.offset }
            return a.element.quality > b.element.quality
        }.map(\.element.tag)
    }

    private static func trimmed(_ text: Substring) -> String {
        text.trimmingCharacters(in: CharacterSet(charactersIn: " \t"))
    }

    /// The `q` of an entry, 1 without one, `nil` when it is not a number from 0 to 1.
    private static func quality(of parameters: ArraySlice<String>) -> Double? {
        for parameter in parameters {
            let pair = parameter.split(separator: "=", maxSplits: 1, omittingEmptySubsequences: false).map(trimmed)
            guard pair.count == 2, pair[0].lowercased() == "q" else { continue }
            let digits = pair[1]
            let isNumber = !digits.isEmpty && digits.utf8.allSatisfy { (48...57).contains($0) || $0 == 46 }
            guard isNumber, let value = Double(digits), (0...1).contains(value) else { return nil }
            return value
        }
        return 1
    }

    /// One to eight letters, then subtags of one to eight letters or digits.
    private static func isRange(_ tag: String) -> Bool {
        for (index, part) in tag.utf8.split(separator: 45, omittingEmptySubsequences: false).enumerated() {
            let fits = part.allSatisfy { (97...122).contains($0) || (index > 0 && (48...57).contains($0)) }
            if !fits || !(1...8).contains(part.count) { return false }
        }
        return true
    }
}
