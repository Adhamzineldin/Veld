//! A small printer from the rule expression IR back to readable Veld text.
//!
//! It is used by the diff report, the OpenAPI export and the MCP tools. It prints the semantics, not the exact
//! source: `widen` nodes are transparent, a path is its dotted source names, and parentheses
//! appear only where precedence needs them. The grammar is `spec/rules.md` section 3.1.

use veld_ir::{Builtin, Expr, ExprKind, ExprLit, Op, PathRef, Quantifier, Root};

// Binding strength of a node; higher binds tighter.
const IMPLIES: u8 = 1;
const OR: u8 = 2;
const AND: u8 = 3;
const CMP: u8 = 4;
const ADD: u8 = 5;
const MUL: u8 = 6;
const UNARY: u8 = 7;
const ATOM: u8 = 8;

/// The rule expression as Veld source text.
#[must_use]
pub fn expr_text(e: &Expr) -> String {
    node(e, 0, "principal")
}

/// The same, with the caller under the name the contract gives it (`user` for `principal User`).
#[must_use]
pub fn expr_text_as(e: &Expr, caller: &str) -> String {
    node(e, 0, caller)
}

fn op_info(op: Op) -> (&'static str, u8) {
    match op {
        Op::Implies => ("implies", IMPLIES),
        Op::Or => ("||", OR),
        Op::And => ("&&", AND),
        Op::Eq => ("==", CMP),
        Op::Ne => ("!=", CMP),
        Op::Lt => ("<", CMP),
        Op::Le => ("<=", CMP),
        Op::Gt => (">", CMP),
        Op::Ge => (">=", CMP),
        Op::In => ("in", CMP),
        Op::Add => ("+", ADD),
        Op::Sub => ("-", ADD),
        Op::Mul => ("*", MUL),
        Op::Div => ("/", MUL),
        Op::Rem => ("%", MUL),
    }
}

fn builtin_name(f: Builtin) -> &'static str {
    match f {
        Builtin::Len => "len",
        Builtin::Matches => "matches",
        Builtin::StartsWith => "startsWith",
        Builtin::EndsWith => "endsWith",
        Builtin::Contains => "contains",
        Builtin::Days => "days",
        Builtin::Hours => "hours",
        Builtin::Minutes => "minutes",
        Builtin::Seconds => "seconds",
        Builtin::Ms => "ms",
    }
}

fn quantifier_name(q: Quantifier) -> &'static str {
    match q {
        Quantifier::All => "all",
        Quantifier::Any => "any",
        Quantifier::Count => "count",
        Quantifier::Sum => "sum",
    }
}

/// Prints `e`, wrapping it in parentheses when it binds looser than `min`.
fn node(e: &Expr, min: u8, who: &str) -> String {
    let (text, prec) = raw(e, who);
    if prec < min {
        format!("({text})")
    } else {
        text
    }
}

fn list(items: &[Expr], who: &str) -> String {
    items
        .iter()
        .map(|a| node(a, 0, who))
        .collect::<Vec<_>>()
        .join(", ")
}

fn raw(e: &Expr, who: &str) -> (String, u8) {
    match &e.e {
        ExprKind::Lit(l) => lit(l),
        ExprKind::Path(p) => (path(p, who), ATOM),
        ExprKind::Now(_) => ("now".to_string(), ATOM),
        ExprKind::Not(x) => (format!("not {}", node(x, UNARY, who)), UNARY),
        ExprKind::Neg(x) => (format!("-{}", node(x, UNARY, who)), UNARY),
        ExprKind::Bin(b) => bin(b.op, &b.l, &b.r, who),
        ExprKind::Has(p) => (format!("has({})", path(p, who)), ATOM),
        ExprKind::Call(c) => (
            format!("{}({})", builtin_name(c.f), list(&c.args, who)),
            ATOM,
        ),
        ExprKind::Quant(q) => (
            format!(
                "{}({}, {} => {})",
                quantifier_name(q.q),
                node(&q.list, 0, who),
                q.var,
                node(&q.body, 0, who)
            ),
            ATOM,
        ),
        ExprKind::List(items) => (format!("[{}]", list(items, who)), ATOM),
        ExprKind::Widen(x) => raw(x, who),
        ExprKind::Old(x) => (format!("old({})", node(x, 0, who)), ATOM),
    }
}

fn bin(op: Op, l: &Expr, r: &Expr, who: &str) -> (String, u8) {
    let (sym, prec) = op_info(op);
    // `implies` is right associative, a comparison does not associate, the rest are left
    // associative.
    let (lmin, rmin) = match op {
        Op::Implies => (prec + 1, prec),
        Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge | Op::In => (prec + 1, prec + 1),
        Op::And | Op::Or | Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Rem => (prec, prec + 1),
    };
    (
        format!("{} {sym} {}", node(l, lmin, who), node(r, rmin, who)),
        prec,
    )
}

fn path(p: &PathRef, who: &str) -> String {
    let head: Option<&str> = match &p.root {
        Root::SelfValue => None,
        Root::Principal => Some(who),
        Root::Result => Some("result"),
        Root::Var(n) | Root::Param(n) | Root::Fact(n) => Some(n.as_str()),
    };
    let mut parts: Vec<&str> = head.into_iter().collect();
    parts.extend(p.steps.iter().map(|s| s.name.as_str()));
    if parts.is_empty() {
        "self".to_string()
    } else {
        parts.join(".")
    }
}

fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn lit(l: &ExprLit) -> (String, u8) {
    let text = match l {
        ExprLit::Bool(b) => b.to_string(),
        ExprLit::Int(n) | ExprLit::Long(n) => n.to_string(),
        ExprLit::Float(f) => format!("{f:?}"),
        ExprLit::Decimal(d) => d.clone(),
        ExprLit::String(s) => quote(s),
        ExprLit::Enum(e) => format!(".{}", e.name),
    };
    // A negative number is a literal, but it binds like a unary minus when printed.
    let prec = if text.starts_with('-') { UNARY } else { ATOM };
    (text, prec)
}
