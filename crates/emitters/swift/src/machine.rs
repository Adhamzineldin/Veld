//! State machines (`spec/rules.md` section 10): the helpers of an enum with flows.

use veld_codegen::CodeWriter;
use veld_ir::Enum;

/// Writes `nextStates`, `isFinal`, `canTransition(to:)` and, with a timed edge, `timedMoves`.
/// `idents` are the Swift names of the variants.
pub fn write_helpers(w: &mut CodeWriter, name: &str, e: &Enum, idents: &[String]) {
    let ident = |variant: &str| {
        let at = e.variants.iter().position(|v| v.name == variant);
        at.and_then(|i| idents.get(i)).map_or("", String::as_str)
    };
    w.open(format!("extension {name}"));
    w.line("/// The states the contract allows after this one. The server still decides.");
    w.open("public var nextStates: [Self]");
    w.line("switch self {");
    for (v, own) in e.variants.iter().zip(idents) {
        // The order of the declaration, each state once.
        let next: Vec<String> = e
            .variants
            .iter()
            .zip(idents)
            .filter(|(to, _)| e.flows.iter().any(|f| f.from == v.name && f.to == to.name))
            .map(|(_, id)| format!(".{id}"))
            .collect();
        w.line(format!("case .{own}: return [{}]", next.join(", ")));
    }
    w.line("}");
    w.close().blank();
    w.line("/// Whether the machine ends here.");
    let finals: Vec<String> = e.finals.iter().map(|f| format!(".{}", ident(f))).collect();
    w.line(format!(
        "public var isFinal: Bool {{ {} }}",
        if finals.is_empty() {
            "false".to_string()
        } else {
            format!("[{}].contains(self)", finals.join(", "))
        }
    ));
    w.blank();
    w.line("/// Whether the contract has a move from this state to `state`.");
    w.line("public func canTransition(to state: Self) -> Bool { nextStates.contains(state) }");
    if e.has_timed_edge() {
        w.blank();
        w.line("/// The moves the server makes by itself after a time.");
        w.line("public static let timedMoves: [TimedMove<Self>] = [")
            .indent();
        for f in &e.flows {
            if let Some(ms) = &f.after_ms {
                w.line(format!(
                    ".init(from: .{}, to: .{}, milliseconds: {ms}),",
                    ident(&f.from),
                    ident(&f.to)
                ));
            }
        }
        w.dedent().line("]");
    }
    w.close();
}
