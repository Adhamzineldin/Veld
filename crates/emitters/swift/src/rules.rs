//! The invariants and the derived fields of a model, as a `RuleSet` of the runtime
//! (`spec/rules.md` sections 5 and 17).

use veld_codegen::{CodeWriter, GenDiagnostic};
use veld_ir::{Decl, Expr, ExprKind, Field, Origin, Scalar, Type};

use crate::expr::SwiftExpr;
use crate::tree::{Form, Tree};
use crate::types::write_fn;
use crate::util::{WIDTH, str_array, swift_str};

/// Whether a client has something to check or to compute for the declaration. Audited rules are
/// the server's.
#[must_use]
pub fn has_rules(d: &Decl) -> bool {
    d.has_derived() || d.rules().iter().any(|r| r.rollout.is_none())
}

/// The `E0801` of a rule the generator cannot print.
fn unsupported(d: &Decl, what: &str, why: &str, origin: &Origin) -> GenDiagnostic {
    let mut diag = GenDiagnostic::new(
        "E0801",
        format!(
            "`{}`: the swift generator cannot represent {why} in {what}",
            d.qualified
        ),
    );
    diag.origin = Some(origin.clone());
    diag
}

/// `extension X { static let rules = RuleSet(...) }`.
pub fn write_rule_set(
    w: &mut CodeWriter,
    tree: &Tree<'_>,
    d: &Decl,
    diags: &mut Vec<GenDiagnostic>,
) {
    let mut printer = SwiftExpr::new(tree, d.id);
    w.open(format!("extension {}", tree.type_name(d.id)));
    w.line("static let rules = RuleSet(").indent();
    let rules: Vec<_> = d.rules().iter().filter(|r| r.rollout.is_none()).collect();
    let derived = d.derived_fields();
    if !derived.is_empty() {
        w.line("derived: [").indent();
        for f in &derived {
            write_derived(w, tree, &mut printer, f);
        }
        w.dedent();
        w.line(if rules.is_empty() { "])" } else { "]," });
    }
    if !rules.is_empty() {
        w.line("rules: [").indent();
        for r in &rules {
            let mut head = vec![
                swift_str(&r.id),
                swift_str(&r.name),
                format!("reads: {}", str_array(&r.reads)),
            ];
            if let Some(m) = &r.message {
                head.push(format!("message: {}", swift_str(m)));
            }
            if r.reads_readonly {
                head.push("readsServerFields: true".into());
            }
            if let Some(flag) = &r.flag {
                head.push(format!("flag: {}", swift_str(flag)));
            }
            write_closure(w, &head, &printer.statement(&r.expr));
        }
        w.dedent().line("])");
    }
    w.dedent();
    w.close();
    if printer.unsupported().is_empty() {
        return;
    }
    let origin = d.rules().first().map_or(&d.origin, |r| &r.origin);
    for why in printer.unsupported() {
        diags.push(unsupported(d, "its rules", why, origin));
    }
}

/// `.init("id", "name", reads: [...]) { v in <body> },`
fn write_closure(w: &mut CodeWriter, head: &[String], body: &str) {
    w.line(".init(").indent();
    let line = head.join(", ");
    w.line(if line.len() + 16 <= WIDTH {
        line
    } else {
        head.join(",\n")
    });
    w.dedent();
    // A closure that does not read the value would warn about `v`.
    let var = if body.contains("v.") { "v" } else { "_" };
    w.line(format!(") {{ {var} in")).indent();
    w.line(body);
    w.dedent().line("},");
}

fn write_derived(w: &mut CodeWriter, tree: &Tree<'_>, printer: &mut SwiftExpr<'_, '_>, f: &Field) {
    let Some(expr) = &f.derived else {
        return;
    };
    let head = vec![
        swift_str(f.derived_id.as_deref().unwrap_or_default()),
        swift_str(&f.name),
        format!("wire: {}", swift_str(&f.wire)),
        format!("reads: {}", str_array(&f.derived_reads())),
    ];
    let body = match derived_writer(f, expr) {
        Writer::Copy => printer.raw_path(expr).unwrap_or_default(),
        Writer::Call(name) => {
            let code = printer.statement(expr);
            match code.strip_prefix("try ") {
                Some(rest) => format!("try {name}({rest})"),
                None => format!("{name}({code})"),
            }
        }
        Writer::Checked(name) => {
            let code = printer.statement(expr);
            format!("try {name}({})", code.strip_prefix("try ").unwrap_or(&code))
        }
        Writer::Type => {
            let code = printer.statement(expr);
            format!("{}({code})", write_fn(tree, &f.ty, Form::Full))
        }
        Writer::None => {
            printer.refuse_derived(f);
            ".null".to_string()
        }
    };
    write_closure(w, &head, &body);
}

/// How the value of a derived expression becomes `Json`.
enum Writer {
    /// A plain field keeps its text: an instant may have digits below the millisecond.
    Copy,
    Call(&'static str),
    /// A helper that throws when the value has no wire form.
    Checked(&'static str),
    Type,
    None,
}

fn derived_writer(f: &Field, expr: &Expr) -> Writer {
    if matches!(expr.e, ExprKind::Path(_)) {
        return Writer::Copy;
    }
    match &f.ty {
        Type::Scalar(Scalar::Datetime) => Writer::Checked("RuleValue.writeDatetime"),
        Type::Scalar(Scalar::Date) => Writer::Checked("RuleValue.writeDate"),
        Type::Scalar(Scalar::Bool) => Writer::Call("Write.bool"),
        Type::Scalar(Scalar::Int) => Writer::Call("Write.int"),
        Type::Scalar(Scalar::Long) => Writer::Call("Write.long"),
        Type::Scalar(Scalar::Float) => Writer::Call("Write.float"),
        Type::Scalar(Scalar::Decimal) => Writer::Call("Write.decimal"),
        Type::Scalar(Scalar::String) => Writer::Call("Write.string"),
        Type::Decl(_) => Writer::Type,
        Type::Scalar(Scalar::Uuid | Scalar::Bytes | Scalar::Json | Scalar::Time)
        | Type::List(_)
        | Type::Map(_)
        | Type::Page(_) => Writer::None,
    }
}
