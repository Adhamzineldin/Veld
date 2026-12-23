//! Swift identifiers: reserved words, members a generated type already has, and type names that
//! would hide a type the generated code uses.

use std::collections::BTreeSet;

use veld_codegen::naming;

/// Words Swift reserves everywhere. A member with such a name is written in backticks.
const KEYWORDS: [&str; 57] = [
    "associatedtype",
    "class",
    "deinit",
    "enum",
    "extension",
    "fileprivate",
    "func",
    "import",
    "inout",
    "internal",
    "let",
    "open",
    "operator",
    "precedencegroup",
    "private",
    "protocol",
    "public",
    "rethrows",
    "static",
    "struct",
    "subscript",
    "typealias",
    "var",
    "break",
    "case",
    "catch",
    "continue",
    "default",
    "defer",
    "do",
    "else",
    "fallthrough",
    "for",
    "guard",
    "if",
    "in",
    "repeat",
    "return",
    "switch",
    "throw",
    "where",
    "while",
    "as",
    "false",
    "is",
    "nil",
    "super",
    "throws",
    "true",
    "try",
    "await",
    "async",
    "actor",
    "macro",
    "package",
    "some",
    "any",
];

/// Names that mean something else after a dot (`x.self`, `x.init`, `T.Type`), or that a struct or
/// enum gets from `Hashable`. Backticks do not help, so they get a `_`.
const MEMBER_HAZARDS: [&str; 7] = ["self", "init", "Self", "Type", "Protocol", "hashValue", "_"];

/// Static members of every generated enum and union, which share a scope with its cases.
const CASE_HAZARDS: [&str; 7] = [
    "sig", "schema", "read", "write", "allCases", "hash", "encode",
];

/// Types the generated code of a declaration names. A declaration of the same name in the
/// namespace of its package would hide them.
const TYPE_HAZARDS: [&str; 47] = [
    "Any",
    "AnyObject",
    "Bool",
    "Boxed",
    "CaseIterable",
    "Data",
    "Double",
    "Draft",
    "Hashable",
    "Input",
    "Int",
    "Int32",
    "Int64",
    "Issue",
    "Json",
    "JsonObject",
    "Never",
    "Optional",
    "Page",
    "Payload",
    "PolicyDecision",
    "PolicyVerdict",
    "Protocol",
    "Read",
    "RuleObject",
    "RuleSet",
    "RuleValue",
    "Rules",
    "Self",
    "Sendable",
    "StateMachine",
    "String",
    "TimedMove",
    "Type",
    "UUID",
    "VeldDate",
    "VeldDecimal",
    "VeldDraft",
    "VeldError",
    "VeldErrorContext",
    "VeldInput",
    "VeldInstant",
    "VeldReader",
    "VeldSchema",
    "VeldTime",
    "Violation",
    "Write",
];

/// `VeldValue` belongs to [`TYPE_HAZARDS`] too; it is apart because a contract may well have it.
const VALUE_PROTOCOL: &str = "VeldValue";

/// Standard library, Foundation and SwiftUI types that an app uses next to the generated module.
/// A declaration with such a name gets no top-level alias, because the alias would make the plain
/// name ambiguous in the app. The names the runtime uses are added by [`crate::runtime`].
const NO_ALIAS: [&str; 122] = [
    "Actor",
    "Animation",
    "AnyView",
    "App",
    "Array",
    "ArraySlice",
    "AsyncSequence",
    "AsyncStream",
    "AsyncThrowingStream",
    "AttributedString",
    "Binding",
    "Body",
    "Bundle",
    "Button",
    "Calendar",
    "Canvas",
    "Character",
    "CharacterSet",
    "Circle",
    "Clock",
    "ClosedRange",
    "Codable",
    "CodingKey",
    "Collection",
    "Color",
    "Comparable",
    "Data",
    "Date",
    "DateComponents",
    "DateFormatter",
    "DateInterval",
    "Decimal",
    "Decodable",
    "Decoder",
    "Dictionary",
    "Dimension",
    "DispatchQueue",
    "Duration",
    "Encodable",
    "Encoder",
    "Environment",
    "Equatable",
    "Error",
    "Event",
    "FileHandle",
    "FileManager",
    "Float",
    "Font",
    "Form",
    "Formatter",
    "Gesture",
    "Grid",
    "Group",
    "Hashable",
    "Hasher",
    "Host",
    "Identifiable",
    "Image",
    "IndexPath",
    "IndexSet",
    "Instant",
    "Item",
    "Iterator",
    "JSONDecoder",
    "JSONEncoder",
    "KeyPath",
    "Label",
    "Layout",
    "Link",
    "List",
    "Locale",
    "Logger",
    "MainActor",
    "Map",
    "Measurement",
    "Menu",
    "Mirror",
    "Never",
    "Notification",
    "NotificationCenter",
    "Object",
    "Observable",
    "Operation",
    "OperationQueue",
    "Path",
    "Picker",
    "Pipe",
    "Port",
    "Predicate",
    "Process",
    "ProcessInfo",
    "Progress",
    "Range",
    "Regex",
    "Result",
    "RunLoop",
    "Scanner",
    "Scene",
    "Section",
    "Sequence",
    "Set",
    "Shape",
    "Slice",
    "State",
    "Stream",
    "Substring",
    "Tab",
    "Table",
    "Task",
    "TaskGroup",
    "Text",
    "Thread",
    "TimeInterval",
    "TimeZone",
    "Timer",
    "Toggle",
    "Transaction",
    "URL",
    "Unit",
    "UserDefaults",
    "View",
    "Void",
];

fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `name` in backticks when Swift reserves it.
#[must_use]
pub fn quoted(name: &str) -> String {
    if KEYWORDS.contains(&name) {
        format!("`{name}`")
    } else {
        name.to_string()
    }
}

/// A member's name as an argument label: only three words need backticks there, and the compiler
/// warns about the others.
#[must_use]
pub fn label(ident: &str) -> &str {
    let name = bare(ident);
    if matches!(name, "inout" | "var" | "let") {
        ident
    } else {
        name
    }
}

/// `name` without backticks, as it is written inside a longer name or a comment.
#[must_use]
pub fn bare(name: &str) -> &str {
    name.trim_matches('`')
}

fn camel(name: &str) -> String {
    let id = naming::camel(name);
    if is_identifier(&id) {
        id
    } else {
        format!("_{id}")
    }
}

/// A property, parameter or method name.
#[must_use]
pub fn member(name: &str) -> String {
    let id = camel(name);
    if MEMBER_HAZARDS.contains(&id.as_str()) {
        format!("{id}_")
    } else {
        quoted(&id)
    }
}

/// The name of an enum case. `reserved` are the static members the enum has besides the usual
/// ones.
#[must_use]
pub fn case(name: &str, reserved: &[&str]) -> String {
    let id = camel(name);
    let taken = [&MEMBER_HAZARDS[..], &CASE_HAZARDS[..], reserved].concat();
    if taken.contains(&id.as_str()) {
        format!("{id}_")
    } else {
        quoted(&id)
    }
}

/// The names of `members`, made unique by a `_` on later duplicates, in order.
#[must_use]
pub fn unique(members: Vec<String>) -> Vec<String> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    members
        .into_iter()
        .map(|m| {
            let mut id = m;
            while seen.contains(&id) {
                id = format!("{}_", bare(&id));
            }
            seen.insert(id.clone());
            id
        })
        .collect()
}

/// The name of a type for a declaration of the contract, inside the namespace of its package.
/// `namespaces` are the namespaces of the output, which the generated code names too.
#[must_use]
pub fn type_name(name: &str, namespaces: &BTreeSet<String>) -> String {
    let mut chars = name.chars();
    let id: String = match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    };
    let id = if is_identifier(&id) {
        id
    } else {
        format!("T{}", naming::pascal(&id))
    };
    if TYPE_HAZARDS.contains(&id.as_str()) || id == VALUE_PROTOCOL || namespaces.contains(&id) {
        format!("{id}_")
    } else {
        id
    }
}

/// Whether a top-level alias of this name could hide a type the app or the runtime uses.
#[must_use]
pub fn no_alias(name: &str) -> bool {
    NO_ALIAS.contains(&name) || TYPE_HAZARDS.contains(&name) || name == VALUE_PROTOCOL
}

/// Whether `name` can be the name of a Swift module.
#[must_use]
pub fn is_module_name(name: &str) -> bool {
    is_identifier(name) && name != "_" && !KEYWORDS.contains(&name) && !no_alias(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_words_are_quoted_or_renamed() {
        assert_eq!(member("class"), "`class`");
        assert_eq!(member("init"), "init_");
        assert_eq!(member("created_at"), "createdAt");
        assert_eq!(member("__proto__"), "proto");
        assert_eq!(member("_"), "__");
        assert_eq!(label("`class`"), "class");
        assert_eq!(label("`inout`"), "`inout`");
        assert_eq!(case("sig", &[]), "sig_");
        assert_eq!(case("default", &[]), "`default`");
        assert_eq!(case("isFinal", &["isFinal"]), "isFinal_");
    }

    #[test]
    fn later_duplicates_get_a_suffix() {
        let names = vec!["a".to_string(), "`in`".into(), "a".into(), "`in`".into()];
        assert_eq!(unique(names), ["a", "`in`", "a_", "in_"]);
    }

    #[test]
    fn a_type_never_hides_one_the_code_uses() {
        let ns = BTreeSet::from(["OrdersAPI".to_string()]);
        assert_eq!(type_name("String", &ns), "String_");
        assert_eq!(type_name("OrdersAPI", &ns), "OrdersAPI_");
        assert_eq!(type_name("order", &ns), "Order");
        assert_eq!(type_name("Error", &ns), "Error");
    }

    #[test]
    fn module_names_are_identifiers() {
        assert!(is_module_name("VeldGenerated"));
        assert!(!is_module_name("my-api"));
        assert!(!is_module_name("Foundation Kit"));
        assert!(!is_module_name("String"));
    }
}
